/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Local file, stream, temporary path and filename operations.
//!
//! Text helpers use UTF-8. The explicit append overload does not create a
//! missing file. Regex filters are caller-supplied whole-name predicates.
//! The JVM shutdown hook maps to an explicit DeleteOnExitPathHook guard.
//! URL recognition is syntactic and installs no transport or remote provider.
#![allow(non_snake_case)]
use super::{
    java_trim, nio::DeleteOnExitPathHook, BlockCompressedInputStream,
    BlockCompressedStreamConstants, BufferedLineReader, CloseableIterator, CustomGzipOutputStream,
    DelegatingIterator, FileExtensions as Ext, GzipPieces, GzipQueue, GzipReader,
    IterableOnceIterator, Md5CalculatingOutputStream, Whole,
};
use crate::htsjdk::{
    io::{HtsPath, IOPath},
    samtools::{
        cram::io::{CRAMByteReader, CramInput},
        seekablestream::{SeekableBufferedStream, SeekableFileStream, SeekableStream},
        Defaults,
    },
};
use std::{
    env, fmt,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Write},
    net::Ipv6Addr,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicI32, AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static LEVEL: AtomicI32 = AtomicI32::new(Defaults::COMPRESSION_LEVEL);
const BUFFER: usize = Defaults::NON_ZERO_BUFFER_SIZE as usize;
type Result<T> = std::result::Result<T, IOUtilError>;

#[derive(Debug)]
pub struct IOUtilError {
    class: &'static str,
    message: String,
    cause: Option<io::Error>,
}
/// Java reads the lines of a file with a decoder that rejects text that is not UTF-8. The length it
/// reports was observed for all sequences of up to four bytes out of 25 that cover every kind: that of
/// Rust, but the beginning of an encoded surrogate counts as two bytes and a whole one as three.
fn malformed_text(error: std::string::FromUtf8Error) -> IOUtilError {
    let place = error.utf8_error();
    let rest = &error.as_bytes()[place.valid_up_to()..];
    let length = match rest {
        [0xED, 0xA0..=0xBF, 0x80..=0xBF, ..] => 3,
        [0xED, 0xA0..=0xBF, ..] => 2,
        _ => place.error_len().unwrap_or(rest.len()),
    };
    let cause = IOUtilError::new(
        "java.nio.charset.MalformedInputException",
        format!("Input length = {length}"),
    );
    let message = format!("{}: {}", cause.class, cause.message);
    IOUtilError::new("java.io.UncheckedIOException", message).caused(io::Error::other(cause))
}

impl IOUtilError {
    pub(crate) fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
            cause: None,
        }
    }
    fn caused(mut self, source: io::Error) -> Self {
        self.cause = Some(source);
        self
    }
    fn sam(message: impl Into<String>) -> Self {
        Self::new("htsjdk.samtools.SAMException", message)
    }
    fn argument(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalArgumentException", message)
    }
    fn state(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalStateException", message)
    }
    fn runtime(message: impl Into<String>) -> Self {
        Self::new("htsjdk.samtools.util.RuntimeIOException", message)
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> &str {
        &self.message
    }
    pub fn getCause(&self) -> Option<&io::Error> {
        self.cause.as_ref()
    }
}
impl fmt::Display for IOUtilError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for IOUtilError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_ref().map(|e| e as _)
    }
}
impl From<io::Error> for IOUtilError {
    fn from(e: io::Error) -> Self {
        Self::new("java.io.IOException", e.to_string()).caused(e)
    }
}

enum Output {
    File(File),
    Gzip(Box<CustomGzipOutputStream<File>>),
    Pieces(Box<GzipPieces<File>>),
}
/// An explicitly closable output stream. Closing a gzip stream writes its trailer.
pub struct IOUtilOutput(Option<Output>);
impl IOUtilOutput {
    /// Release the output without completing a partial gzip member.
    pub fn abort(&mut self) {
        match self.0.take() {
            Some(Output::Gzip(mut gzip)) => gzip.abort(),
            Some(Output::Pieces(pieces)) => pieces.abort(),
            Some(Output::File(_)) | None => {}
        }
    }
    /// Report a failed write that the caller could not yet see, because the
    /// data are still being compressed. Other streams report it at once.
    pub fn check(&self) -> io::Result<()> {
        match &self.0 {
            Some(Output::Pieces(pieces)) => pieces.check(),
            _ => Ok(()),
        }
    }
    fn writer(&mut self) -> io::Result<&mut dyn Write> {
        match self.0.as_mut() {
            Some(Output::File(f)) => Ok(f),
            Some(Output::Gzip(g)) => Ok(g.as_mut()),
            Some(Output::Pieces(g)) => Ok(g.as_mut()),
            None => Err(io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed")),
        }
    }
    pub fn close(&mut self) -> io::Result<()> {
        match self.0.take() {
            Some(Output::File(mut f)) => f.flush(),
            Some(Output::Gzip(mut g)) => g.close(),
            Some(Output::Pieces(g)) => g.close(),
            None => Ok(()),
        }
    }
}
impl Drop for IOUtilOutput {
    fn drop(&mut self) {
        // Match GzEncoder on implicit close. Explicit abort has taken the stream.
        if let Some(Output::Pieces(g)) = self.0.take() {
            let _ = g.close();
        }
    }
}
impl Write for IOUtilOutput {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writer()?.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer()?.flush()
    }
}

/// One line of lookahead, released on exhaustion or explicit close.
pub struct IOUtilLines {
    reader: BufferedLineReader<BufReader<Box<dyn Read>>>,
    next: Option<String>,
}
impl Iterator for IOUtilLines {
    type Item = Result<String>;
    fn next(&mut self) -> Option<Self::Item> {
        let current = self.next.take()?;
        match self.reader.readLine() {
            Ok(line) => {
                if line.is_none() {
                    self.close();
                }
                self.next = line;
                Some(Ok(current))
            }
            Err(e) => Some(Err(IOUtilError::runtime(e.to_string()).caused(e))),
        }
    }
}
impl CloseableIterator for IOUtilLines {
    fn hasNext(&mut self) -> bool {
        self.next.is_some()
    }
    fn close(&mut self) {
        self.reader.close();
    }
}

/// `new BufferedReader(new InputStreamReader(openFileForReading(path)), size)`,
/// before the bytes are decoded.
pub(crate) fn open_text(path: &Path, size: usize) -> Result<BufReader<Box<dyn Read>>> {
    let input: Box<dyn Read> = if IOUtil::hasGzipFileExtension(path) {
        Box::new(open_gzip(path)?.text(size))
    } else {
        IOUtil::openFileForReading(path)?
    };
    Ok(BufReader::with_capacity(size, input))
}
fn open_gzip(path: &Path) -> Result<GzipReader<Whole<File>>> {
    let file = File::open(path)
        .map_err(IOUtil::unopened(path))
        .map_err(read_failure(path))?;
    GzipReader::from_read(file, Some(path)).map_err(read_failure(path))
}

pub struct IOUtil;
impl IOUtil {
    /// The path of `new File(String)`: Java joins repeated separators and drops
    /// the last one, but keeps `.` and `..`.
    pub fn filePath(path: impl Into<PathBuf>) -> PathBuf {
        let path = path.into();
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStringExt;
            let mut name = path.into_os_string().into_vec();
            name.dedup_by(|next, last| *next == b'/' && *last == b'/');
            if name.len() > 1 && name.ends_with(b"/") {
                name.pop();
            }
            PathBuf::from(std::ffi::OsString::from_vec(name))
        };
        path
    }
    /// The path of `File.getAbsolutePath()`, which keeps `.` and `..`, unlike
    /// `std::path::absolute`. The empty path is the working directory.
    pub fn absolutePath(path: impl AsRef<Path>) -> io::Result<PathBuf> {
        let path = path.as_ref();
        let full = if path.is_absolute() {
            path.to_owned()
        } else {
            env::current_dir()?.join(path)
        };
        Ok(Self::filePath(full))
    }
    /// A diagnostic must not fail if the working directory has disappeared.
    pub(crate) fn displayPath(path: impl AsRef<Path>) -> PathBuf {
        absolute(path.as_ref())
    }

    pub(crate) fn displayUri(path: &Path) -> String {
        super::file_uri(path).unwrap_or_else(|_| path.display().to_string())
    }

    pub const STANDARD_BUFFER_SIZE: i32 = Defaults::NON_ZERO_BUFFER_SIZE;
    pub const ONE_GB: i64 = 1 << 30;
    pub const TWO_GBS: i64 = 2 * Self::ONE_GB;
    pub const FIVE_GBS: i64 = 5 * Self::ONE_GB;
    pub const VCF_FILE_EXTENSION: &'static str = Ext::VCF;
    pub const VCF_INDEX_EXTENSION: &'static str = Ext::VCF_INDEX;
    pub const BCF_FILE_EXTENSION: &'static str = Ext::BCF;
    pub const COMPRESSED_VCF_FILE_EXTENSION: &'static str = Ext::COMPRESSED_VCF;
    pub const COMPRESSED_VCF_INDEX_EXTENSION: &'static str = Ext::COMPRESSED_VCF_INDEX;
    pub const VCF_EXTENSIONS_LIST: &'static [&'static str] = Ext::VCF_LIST;
    pub const VCF_EXTENSIONS: &'static [&'static str] = Ext::VCF_LIST;
    pub const INTERVAL_LIST_FILE_EXTENSION: &'static str = Ext::INTERVAL_LIST;
    pub const SAM_FILE_EXTENSION: &'static str = Ext::SAM;
    pub const DICT_FILE_EXTENSION: &'static str = Ext::DICT;
    pub const BLOCK_COMPRESSED_EXTENSIONS: &'static [&'static str] = Ext::BLOCK_COMPRESSED;
    pub const GZIP_HEADER_READ_LENGTH: i32 = 8000;

    pub fn setCompressionLevel(level: i32) -> Result<()> {
        if !(0..=9).contains(&level) {
            return Err(IOUtilError::argument(format!(
                "Invalid compression level: {level}"
            )));
        }
        LEVEL.store(level, Ordering::Relaxed);
        Ok(())
    }
    pub fn getCompressionLevel() -> i32 {
        LEVEL.load(Ordering::Relaxed)
    }

    pub fn toBufferedStream<R: Read>(input: R) -> BufReader<R> {
        BufReader::with_capacity(BUFFER, input)
    }
    pub fn maybeBufferInputStream<'a>(input: impl Read + 'a) -> Box<dyn Read + 'a> {
        Self::maybeBufferInputStreamWithSize(input, Defaults::BUFFER_SIZE)
    }
    pub fn maybeBufferInputStreamWithSize<'a>(
        input: impl Read + 'a,
        size: i32,
    ) -> Box<dyn Read + 'a> {
        if size > 0 {
            Box::new(BufReader::with_capacity(size as usize, input))
        } else {
            Box::new(input)
        }
    }
    pub fn maybeBufferOutputStream<'a>(out: impl Write + 'a) -> Box<dyn Write + 'a> {
        Self::maybeBufferOutputStreamWithSize(out, Defaults::BUFFER_SIZE)
    }
    pub fn maybeBufferOutputStreamWithSize<'a>(
        out: impl Write + 'a,
        size: i32,
    ) -> Box<dyn Write + 'a> {
        if size > 0 {
            Box::new(BufWriter::with_capacity(size as usize, out))
        } else {
            Box::new(out)
        }
    }
    pub fn maybeBufferReader<'a>(reader: impl Read + 'a) -> Box<dyn Read + 'a> {
        Self::maybeBufferInputStream(reader)
    }
    pub fn maybeBufferReaderWithSize<'a>(reader: impl Read + 'a, size: i32) -> Box<dyn Read + 'a> {
        Self::maybeBufferInputStreamWithSize(reader, size)
    }
    pub fn maybeBufferWriter<'a>(writer: impl Write + 'a) -> Box<dyn Write + 'a> {
        Self::maybeBufferOutputStream(writer)
    }
    pub fn maybeBufferWriterWithSize<'a>(
        writer: impl Write + 'a,
        size: i32,
    ) -> Box<dyn Write + 'a> {
        Self::maybeBufferOutputStreamWithSize(writer, size)
    }
    pub fn maybeBufferedSeekableStream<'a>(
        stream: impl SeekableStream + 'a,
    ) -> Result<Box<dyn SeekableStream + 'a>> {
        Self::maybeBufferedSeekableStreamWithSize(stream, Defaults::BUFFER_SIZE)
    }
    pub fn maybeBufferedSeekableStreamWithSize<'a>(
        stream: impl SeekableStream + 'a,
        size: i32,
    ) -> Result<Box<dyn SeekableStream + 'a>> {
        if size > 0 {
            Ok(Box::new(SeekableBufferedStream::withBufferSize(
                stream, size,
            )?))
        } else {
            Ok(Box::new(stream))
        }
    }
    pub fn maybeBufferedSeekableFile(path: impl AsRef<Path>) -> Result<Box<dyn SeekableStream>> {
        let stream = SeekableFileStream::new(path)
            .map_err(|e| IOUtilError::runtime(e.to_string()).caused(e))?;
        Self::maybeBufferedSeekableStream(stream)
    }

    pub fn transferByStream(
        input: &mut (impl Read + ?Sized),
        out: &mut (impl Write + ?Sized),
        bytes: i64,
    ) -> Result<()> {
        let mut buf = vec![0; BUFFER];
        let mut remaining = bytes;
        let failure =
            |e: io::Error| IOUtilError::runtime(format!("java.io.IOException: {e}")).caused(e);
        while remaining > 0 {
            let limit = remaining.min(BUFFER as i64) as usize;
            let n = input.read(&mut buf[..limit]).map_err(failure)?;
            if n == 0 {
                // InputStream.read returned -1, which HTSJDK forwards as
                // the write length. Use the array-output bounds diagnostic.
                return Err(IOUtilError::new(
                    "java.lang.IndexOutOfBoundsException",
                    format!("Range [0, 0 + -1) out of bounds for length {BUFFER}"),
                ));
            }
            out.write_all(&buf[..n]).map_err(failure)?;
            remaining -= n as i64;
        }
        Ok(())
    }
    pub fn copyStream(
        input: &mut (impl Read + ?Sized),
        out: &mut (impl Write + ?Sized),
    ) -> Result<()> {
        let mut buf = vec![0; BUFFER];
        let failure = |e: io::Error| IOUtilError::sam("Exception copying stream").caused(e);
        loop {
            let n = input.read(&mut buf).map_err(failure)?;
            if n == 0 {
                return Ok(());
            }
            out.write_all(&buf[..n]).map_err(failure)?;
        }
    }
    pub fn isRegularPath(path: impl AsRef<Path>) -> bool {
        let path = path.as_ref();
        !path.exists() || path.is_file()
    }
    pub fn assertInputIsValid(input: &str) -> Result<()> {
        Self::assertInputIsValidNullable(Some(input))
    }
    pub fn assertInputIsValidNullable(input: Option<&str>) -> Result<()> {
        let input =
            input.ok_or_else(|| IOUtilError::argument("Cannot check validity of null input."))?;
        if Self::isUrl(input) {
            Ok(())
        } else {
            Self::assertFileIsReadable(Self::filePath(input))
        }
    }
    pub fn assertInputsAreValid(inputs: impl IntoIterator<Item = impl AsRef<str>>) -> Result<()> {
        for input in inputs {
            Self::assertInputIsValid(input.as_ref())?;
        }
        Ok(())
    }
    pub fn assertFileIsReadable(path: impl AsRef<Path>) -> Result<()> {
        Self::assertFileIsReadableNullable(Some(path.as_ref()))
    }
    pub fn assertFileIsReadableNullable(path: Option<&Path>) -> Result<()> {
        let path = nonnull(path)?;
        let p = nio(path);
        let reason = if !p.exists() {
            "Cannot read non-existent file: "
        } else if p.is_dir() {
            "Cannot read file because it is a directory: "
        } else if !access(p, false) {
            "File exists but is not readable: "
        } else {
            return Ok(());
        };
        Err(IOUtilError::sam(format!("{reason}{}", uri(path))))
    }
    pub fn assertFilesAreReadable(paths: impl IntoIterator<Item = impl AsRef<Path>>) -> Result<()> {
        for p in paths {
            Self::assertFileIsReadable(p)?;
        }
        Ok(())
    }
    pub fn assertPathsAreReadable(paths: impl IntoIterator<Item = impl AsRef<Path>>) -> Result<()> {
        Self::assertFilesAreReadable(paths)
    }
    pub fn assertFileIsWritable(path: impl AsRef<Path>) -> Result<()> {
        Self::assertFileIsWritableNullable(Some(path.as_ref()))
    }
    pub fn assertFileIsWritableNullable(path: Option<&Path>) -> Result<()> {
        let p = nonnull(path)?;
        let full = absolute(p);
        if !p.exists() {
            let parent = full.parent().unwrap_or(&full);
            let reason = if !parent.exists() {
                "Neither file nor parent directory exist."
            } else if !parent.is_dir() {
                "File does not exist and parent is not a directory."
            } else if !access(parent, true) {
                "File does not exist and parent directory is not writable.."
            } else {
                return Ok(());
            };
            return Err(IOUtilError::sam(format!(
                "Cannot write file: {}. {reason}",
                full.display()
            )));
        }
        if p.is_dir() {
            return Err(IOUtilError::sam(format!(
                "Cannot write file because it is a directory: {}",
                full.display()
            )));
        }
        if !access(p, true) {
            return Err(IOUtilError::sam(format!(
                "File exists but is not writable: {}",
                full.display()
            )));
        }
        Ok(())
    }
    pub fn assertFilesAreWritable(paths: impl IntoIterator<Item = impl AsRef<Path>>) -> Result<()> {
        for p in paths {
            Self::assertFileIsWritable(p)?;
        }
        Ok(())
    }
    pub fn assertDirectoryIsWritable(path: impl AsRef<Path>) -> Result<()> {
        Self::assertDirectoryIsWritableNullable(Some(path.as_ref()))
    }
    pub fn assertDirectoryIsWritableNullable(path: Option<&Path>) -> Result<()> {
        let path = nonnull(path)?;
        let p = nio(path);
        let reason = if !p.exists() {
            "Directory does not exist: "
        } else if !p.is_dir() {
            "Cannot write to directory because it is not a directory: "
        } else if !access(p, true) {
            "Directory exists but is not writable: "
        } else {
            return Ok(());
        };
        Err(IOUtilError::sam(format!("{reason}{}", uri(path))))
    }
    pub fn assertDirectoryIsReadable(path: impl AsRef<Path>) -> Result<()> {
        Self::assertDirectoryIsReadableNullable(Some(path.as_ref()))
    }
    pub fn assertDirectoryIsReadableNullable(path: Option<&Path>) -> Result<()> {
        let p = nonnull(path)?;
        let reason = if !p.exists() {
            "Directory does not exist: "
        } else if !p.is_dir() {
            "Cannot read from directory because it is not a directory: "
        } else if !access(p, false) {
            "Directory exists but is not readable: "
        } else {
            return Ok(());
        };
        Err(IOUtilError::sam(format!(
            "{reason}{}",
            absolute(p).display()
        )))
    }
    pub fn assertFilesEqual(left: impl AsRef<Path>, right: impl AsRef<Path>) -> Result<()> {
        let (a, b) = (left.as_ref(), right.as_ref());
        let (la, lb) = (file_size(a), file_size(b));
        if la != lb {
            return Err(IOUtilError::sam(format!(
                "File {} is {la} bytes but file {} is {lb} bytes.",
                a.display(),
                b.display()
            )));
        }
        let failure = |e| {
            IOUtilError::sam(format!(
                "Exception comparing files {} and {}",
                a.display(),
                b.display()
            ))
            .caused(e)
        };
        let mut f = File::open(a).map_err(failure)?;
        let mut g = File::open(b).map_err(failure)?;
        let (mut x, mut y) = (vec![0; 1 << 20], vec![0; 1 << 20]);
        loop {
            let nx = f.read(&mut x).map_err(failure)?;
            if nx == 0 {
                return Ok(());
            }
            let ny = g.read(&mut y).map_err(failure)?;
            if nx != ny {
                return Err(IOUtilError::sam(
                    "Unexpected EOF comparing files that are supposed to be the same length.",
                ));
            }
            if x != y {
                return Err(IOUtilError::sam(format!(
                    "Files {} and {} differ.",
                    a.display(),
                    b.display()
                )));
            }
        }
    }
    pub fn assertFileSizeNonZero(path: impl AsRef<Path>) -> Result<()> {
        let p = path.as_ref();
        if file_size(p) == 0 {
            return Err(IOUtilError::sam(format!(
                "{} has length 0",
                absolute(p).display()
            )));
        }
        Ok(())
    }

    // Files.createTempFile and Files.createTempDirectory preserve the attempted
    // path, even when the entry itself never existed. Keep errno as the source.
    pub(crate) fn tempPathFailure(path: &Path, error: io::Error) -> io::Error {
        let class = match error.kind() {
            io::ErrorKind::PermissionDenied => "AccessDeniedException",
            io::ErrorKind::NotFound => "NoSuchFileException",
            io::ErrorKind::AlreadyExists => "FileAlreadyExistsException",
            _ => "FileSystemException",
        };
        let mut message = format!("java.nio.file.{class}: {}", path.display());
        if class == "FileSystemException" {
            message.push_str(": ");
            message.push_str(Self::osReason(&error).as_str());
        }
        io::Error::new(
            error.kind(),
            super::RuntimeIOException::withMessageAndCause(message, error),
        )
    }

    /// The exception of `java.nio.file.Files` for a file that cannot be opened.
    pub(crate) fn nioOpenFailure(
        path: &Path,
        error: &io::Error,
    ) -> crate::htsjdk::samtools::SAMException {
        let path = path.display();
        let (class, message) = match error.kind() {
            io::ErrorKind::NotFound => ("java.nio.file.NoSuchFileException", path.to_string()),
            io::ErrorKind::PermissionDenied => {
                ("java.nio.file.AccessDeniedException", path.to_string())
            }
            _ => (
                "java.nio.file.FileSystemException",
                format!("{path}: {}", Self::osReason(error)),
            ),
        };
        crate::htsjdk::samtools::SAMException::withClassName(class, message)
    }

    /// The same with the kind of the error, as the cause of another one.
    pub(crate) fn unopened(path: &Path) -> impl Fn(io::Error) -> io::Error + '_ {
        move |e| io::Error::new(e.kind(), Self::nioOpenFailure(path, &e))
    }

    /// The text of an error without the number that Rust adds.
    pub(crate) fn osReason(error: &io::Error) -> String {
        let text = error.to_string();
        match error.raw_os_error() {
            Some(n) => text
                .strip_suffix(&format!(" (os error {n})"))
                .unwrap_or(&text)
                .to_owned(),
            None => text,
        }
    }

    // FileInputStream and FileOutputStream use FileNotFoundException even for
    // permission failures. The map's outer exception describes the operation.
    pub(crate) fn fileStreamOpenFailure(path: &Path, error: io::Error) -> io::Error {
        Self::runtimeIO(error.kind(), Self::fileNotFound(path, &error))
    }
    pub(crate) fn fileNotFound(
        path: &Path,
        error: &io::Error,
    ) -> crate::htsjdk::samtools::SAMException {
        crate::htsjdk::samtools::SAMException::withClassName(
            "java.io.FileNotFoundException",
            format!("{} ({})", path.display(), Self::osReason(error)),
        )
    }
    /// The same for `java.nio.file.Files`.
    pub(crate) fn pathOpenFailure(path: &Path, error: io::Error) -> io::Error {
        Self::runtimeIO(error.kind(), Self::nioOpenFailure(path, &error))
    }
    /// A wrapped exception of the system while a file is read.
    pub(crate) fn unreadable(error: &io::Error) -> io::Error {
        let cause = crate::htsjdk::samtools::SAMException::withClassName(
            "java.io.IOException",
            Self::osReason(error),
        );
        Self::runtimeIO(error.kind(), cause)
    }
    /// `new RuntimeIOException(cause)`.
    pub(crate) fn runtimeIO(
        kind: io::ErrorKind,
        cause: crate::htsjdk::samtools::SAMException,
    ) -> io::Error {
        let message = format!("{}: {cause}", cause.getClassName());
        io::Error::new(
            kind,
            super::RuntimeIOException::withMessageAndCause(message, cause),
        )
    }

    pub(crate) fn nonWritableFileUri(path: &Path) -> Option<String> {
        (path.exists() && !access(path, true)).then(|| uri(path))
    }

    pub fn openFileForReading(path: impl AsRef<Path>) -> Result<Box<dyn Read>> {
        let path = path.as_ref();
        if Self::hasGzipFileExtension(path) {
            Self::openGzipFileForReading(path)
        } else {
            let file = File::open(path).map_err(IOUtil::unopened(path));
            Ok(Box::new(file.map_err(read_failure(path))?))
        }
    }
    pub fn openGzipFileForReading(path: impl AsRef<Path>) -> Result<Box<dyn Read>> {
        Ok(Box::new(open_gzip(path.as_ref())?))
    }
    pub fn openFileForWriting(path: impl AsRef<Path>) -> Result<IOUtilOutput> {
        Self::openFileForWritingAppend(path, false)
    }
    pub fn openFileForWritingAppend(path: impl AsRef<Path>, append: bool) -> Result<IOUtilOutput> {
        Self::openFileForWritingWithOptions(path, &options(append))
    }
    pub fn openFileForWritingWithOptions(
        path: impl AsRef<Path>,
        options: &OpenOptions,
    ) -> Result<IOUtilOutput> {
        let path = path.as_ref();
        if Self::hasGzipFileExtension(path) {
            Self::openGzipFileForWritingWithOptions(path, options)
        } else {
            Ok(IOUtilOutput(Some(Output::File(
                options
                    .open(path)
                    .map_err(IOUtil::unopened(path))
                    .map_err(write_failure(path))?,
            ))))
        }
    }
    pub fn openGzipFileForWriting(path: impl AsRef<Path>, append: bool) -> Result<IOUtilOutput> {
        Self::openGzipFileForWritingWithOptions(path, &options(append))
    }
    pub fn openGzipFileForWritingWithOptions(
        path: impl AsRef<Path>,
        options: &OpenOptions,
    ) -> Result<IOUtilOutput> {
        Self::gzip_output(path.as_ref(), options, false)
    }

    /// Fresh, bulk text output. Pipes, devices and append streams keep the
    /// continuous writer and never wait for a compression job.
    // Equivalence: EQH-GZIP-OUTPUT
    pub fn openFileForBulkWriting(path: impl AsRef<Path>) -> Result<BufWriter<IOUtilOutput>> {
        let path = path.as_ref();
        if !Self::hasGzipFileExtension(path) {
            return Self::openFileForBufferedWriting(path);
        }
        let stream = Self::gzip_output(path, &options(false), true)?;
        Ok(BufWriter::with_capacity(BUFFER, stream))
    }

    fn gzip_output(path: &Path, options: &OpenOptions, bulk: bool) -> Result<IOUtilOutput> {
        let file = options
            .open(path)
            .map_err(IOUtil::unopened(path))
            .map_err(write_failure(path))?;
        if bulk && file.metadata().is_ok_and(|m| m.is_file()) {
            let stream = GzipQueue::new(Self::getCompressionLevel())
                .and_then(|q| q.open(file))
                .map_err(write_failure(path))?;
            return Ok(IOUtilOutput(Some(Output::Pieces(Box::new(stream)))));
        }
        let gzip = if Defaults::BUFFER_SIZE > 0 {
            CustomGzipOutputStream::withBufferSize(
                file,
                Defaults::BUFFER_SIZE,
                Self::getCompressionLevel(),
            )
        } else {
            CustomGzipOutputStream::new(file, Self::getCompressionLevel())
        }
        .map_err(write_failure(path))?;
        Ok(IOUtilOutput(Some(Output::Gzip(Box::new(gzip)))))
    }
    pub fn openFileForBufferedReading(path: impl AsRef<Path>) -> Result<BufReader<Box<dyn Read>>> {
        open_text(path.as_ref(), Defaults::NON_ZERO_BUFFER_SIZE as usize)
    }
    pub fn openFileForBufferedUtf8Reading(
        path: impl AsRef<Path>,
    ) -> Result<BufReader<Box<dyn Read>>> {
        open_text(path.as_ref(), 8192)
    }
    pub fn openFileForBufferedWriting(path: impl AsRef<Path>) -> Result<BufWriter<IOUtilOutput>> {
        Self::openFileForBufferedWritingAppend(path, false)
    }
    pub fn openFileForBufferedWritingAppend(
        path: impl AsRef<Path>,
        append: bool,
    ) -> Result<BufWriter<IOUtilOutput>> {
        Self::openFileForBufferedWritingWithOptions(path, &options(append))
    }
    pub fn openFileForBufferedWritingWithOptions(
        path: impl AsRef<Path>,
        options: &OpenOptions,
    ) -> Result<BufWriter<IOUtilOutput>> {
        Ok(BufWriter::with_capacity(
            BUFFER,
            Self::openFileForWritingWithOptions(path, options)?,
        ))
    }
    pub fn openFileForBufferedUtf8Writing(
        path: impl AsRef<Path>,
    ) -> Result<BufWriter<IOUtilOutput>> {
        Self::openFileForBufferedWriting(path)
    }
    /// As in HTSJDK this hashes bytes before an optional gzip transformation.
    pub fn openFileForMd5CalculatingWriting(
        path: impl AsRef<Path>,
    ) -> Result<Md5CalculatingOutputStream<IOUtilOutput>> {
        let path = path.as_ref();
        Ok(Md5CalculatingOutputStream::withCloseAction(
            Self::openFileForWriting(path)?,
            Some(&Self::addExtension(path, Ext::MD5)),
            IOUtilOutput::close,
        ))
    }
    pub fn copyFile(input: impl AsRef<Path>, output: impl AsRef<Path>) -> Result<()> {
        let (a, b) = (input.as_ref(), output.as_ref());
        let failed = |e| {
            IOUtilError::sam(format!("Error copying {} to {}", a.display(), b.display())).caused(e)
        };
        let mut source = File::open(a).map_err(failed)?;
        let mut target = File::create(b).map_err(failed)?;
        Self::copyStream(&mut source, &mut target)?;
        target.flush().map_err(failed)
    }
    pub fn deleteFiles(paths: impl IntoIterator<Item = impl AsRef<Path>>) {
        Self::deletePaths(paths)
    }
    pub fn deletePaths(paths: impl IntoIterator<Item = impl AsRef<Path>>) {
        for path in paths {
            Self::deletePath(path);
        }
    }
    pub fn deletePath(path: impl AsRef<Path>) {
        let path = path.as_ref();
        if !remove_one(path) {
            crate::err_println!("Could not delete file {}", path.display());
        }
    }
    /// A native caller supplies a compiled pattern's whole-filename match
    /// operation. Directory iteration order and a null listing are preserved.
    pub fn getFilesMatchingRegexp(
        directory: impl AsRef<Path>,
        mut matches: impl FnMut(&str) -> bool,
    ) -> Option<Vec<PathBuf>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(directory).ok()? {
            let entry = entry.ok()?;
            if matches(&entry.file_name().to_string_lossy()) {
                out.push(entry.path());
            }
        }
        Some(out)
    }
    /// Recursive removal does not descend through symlinks, even for the
    /// older File overload. Stop immediately after the first failed removal.
    pub fn deleteDirectoryTree(path: impl AsRef<Path>) -> bool {
        let path = path.as_ref();
        if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            let Ok(children) = fs::read_dir(path) else {
                return false;
            };
            for child in children {
                let Ok(child) = child else { return false };
                if !Self::deleteDirectoryTree(child.path()) {
                    return false;
                }
            }
        }
        remove_one(path)
    }
    pub fn recursiveDelete(path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        let result = match path.symlink_metadata() {
            Ok(m) if m.is_dir() => fs::remove_dir_all(path),
            Ok(_) => fs::remove_file(path),
            Err(e) => Err(e),
        };
        result.map_err(|e| {
            let description = if e.kind() == io::ErrorKind::NotFound {
                format!("java.nio.file.NoSuchFileException: {}", path.display())
            } else {
                format!("java.io.IOException: {e}")
            };
            IOUtilError::runtime(description).caused(e)
        })
    }
    pub fn sizeOfTree(path: impl AsRef<Path>) -> i64 {
        fn sum(path: &Path, ancestors: &mut Vec<PathBuf>) -> i64 {
            let mut total = file_size(path);
            if path.is_dir() {
                let Ok(canonical) = path.canonicalize() else {
                    return total;
                };
                if ancestors.contains(&canonical) {
                    return 0;
                }
                ancestors.push(canonical);
                if let Ok(children) = fs::read_dir(path) {
                    for entry in children.flatten() {
                        total = total.wrapping_add(sum(&entry.path(), ancestors));
                    }
                }
                ancestors.pop();
            }
            total
        }
        sum(path.as_ref(), &mut Vec::new())
    }
    pub fn copyDirectoryTree(
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
    ) -> Result<()> {
        fn copy(src: &Path, dst: &Path, ancestors: &mut Vec<PathBuf>) -> Result<()> {
            if !src.is_dir() {
                return Ok(());
            }
            let canonical = src.canonicalize()?;
            if ancestors.contains(&canonical) {
                return Err(IOUtilError::sam(format!(
                    "Cyclic directory: {}",
                    src.display()
                )));
            }
            ancestors.push(canonical);
            let _ = fs::create_dir(dst);
            for entry in fs::read_dir(src)? {
                let entry = entry?;
                let path = entry.path();
                let to = dst.join(entry.file_name());
                if path.is_dir() {
                    copy(&path, &to, ancestors)?;
                } else {
                    IOUtil::copyFile(path, to)?;
                }
            }
            ancestors.pop();
            Ok(())
        }
        let (src, dst) = (source.as_ref(), destination.as_ref());
        if src.is_dir() && canonical_path(dst)?.starts_with(src.canonicalize()?) {
            return Err(IOUtilError::argument(
                "Destination is inside source directory",
            ));
        }
        copy(src, dst, &mut Vec::new())
    }
    pub fn deleteOnExit(path: impl AsRef<Path>) -> Result<()> {
        DeleteOnExitPathHook::add(path).map_err(IOUtilError::state)
    }
    pub fn newTempFile(
        prefix: &str,
        suffix: &str,
        dirs: &[impl AsRef<Path>],
    ) -> Result<Option<PathBuf>> {
        Self::newTempFileWithMinBytesFree(prefix, Some(suffix), dirs, Self::FIVE_GBS)
    }
    pub fn newTempPath(
        prefix: &str,
        suffix: &str,
        dirs: &[impl AsRef<Path>],
    ) -> Result<Option<PathBuf>> {
        Self::newTempPathWithMinBytesFree(Some(prefix), Some(suffix), dirs, Self::FIVE_GBS)
    }
    pub fn newTempFileWithMinBytesFree(
        prefix: &str,
        suffix: Option<&str>,
        dirs: &[impl AsRef<Path>],
        minimum: i64,
    ) -> Result<Option<PathBuf>> {
        Self::newTempFileWithSpaceProvider(prefix, suffix, dirs, minimum, available_space)
    }
    pub fn newTempPathWithMinBytesFree(
        prefix: Option<&str>,
        suffix: Option<&str>,
        dirs: &[impl AsRef<Path>],
        minimum: i64,
    ) -> Result<Option<PathBuf>> {
        Self::newTempPathWithSpaceProvider(prefix, suffix, dirs, minimum, available_space)
    }
    pub fn newTempFileWithSpaceProvider(
        prefix: &str,
        suffix: Option<&str>,
        dirs: &[impl AsRef<Path>],
        minimum: i64,
        mut space: impl FnMut(&Path) -> io::Result<i64>,
    ) -> Result<Option<PathBuf>> {
        for (i, dir) in dirs.iter().enumerate() {
            let dir = dir.as_ref();
            if i + 1 == dirs.len() || space(dir).unwrap_or(0) > minimum {
                if prefix.encode_utf16().count() < 3 {
                    return Err(IOUtilError::argument(format!(
                        "Prefix string \"{prefix}\" too short: length must be at least 3"
                    )));
                }
                let file = temp_entry(
                    dir,
                    &filename(Path::new(prefix)),
                    suffix.unwrap_or(".tmp"),
                    false,
                    false,
                )?;
                Self::deleteOnExit(&file)?;
                return Ok(Some(file));
            }
        }
        Ok(None)
    }
    pub fn newTempPathWithSpaceProvider(
        prefix: Option<&str>,
        suffix: Option<&str>,
        dirs: &[impl AsRef<Path>],
        minimum: i64,
        mut space: impl FnMut(&Path) -> io::Result<i64>,
    ) -> Result<Option<PathBuf>> {
        for (i, dir) in dirs.iter().enumerate() {
            let dir = dir.as_ref();
            if i + 1 == dirs.len() || space(dir)? > minimum {
                let file = temp_entry(
                    dir,
                    prefix.unwrap_or(""),
                    suffix.unwrap_or(".tmp"),
                    false,
                    true,
                )?;
                Self::deleteOnExit(&file)?;
                return Ok(Some(file));
            }
        }
        Ok(None)
    }
    pub fn getDefaultTmpDir() -> PathBuf {
        // File tests the raw property as a string, before the constructor
        // normalizes separators. "/tmp/user/" therefore needs another "user".
        let base = env::temp_dir();
        let name = user_name();
        let suffix = Path::new(std::path::MAIN_SEPARATOR_STR).join(&name);
        if base.as_os_str().is_empty() {
            return suffix;
        }
        if base
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(suffix.as_os_str().as_encoded_bytes())
        {
            normalize_tmp_dir(base)
        } else {
            normalize_tmp_dir(base.join(name))
        }
    }
    pub fn getDefaultTmpDirPath() -> PathBuf {
        // Path.endsWith("/" + user) compares the whole normalized path
        // because the suffix is absolute. Literal "." components survive.
        let base = normalize_tmp_dir(env::temp_dir());
        let name = user_name();
        let suffix = Path::new(std::path::MAIN_SEPARATOR_STR).join(&name);
        if base.as_os_str() == suffix.as_os_str() {
            base
        } else {
            base.join(name)
        }
    }
    pub fn createTempDir(prefix: &str) -> Result<PathBuf> {
        Self::createTempDirIn(env::temp_dir(), prefix)
    }
    pub fn createTempDirWithSuffix(prefix: &str, more: Option<&str>) -> Result<PathBuf> {
        let more = more.unwrap_or(".tmp");
        let dot = if more.starts_with('.') { "" } else { "." };
        Self::createTempDir(&format!("{prefix}{dot}{more}"))
    }
    pub fn createTempDirIn(parent: impl AsRef<Path>, prefix: &str) -> Result<PathBuf> {
        temp_entry(parent.as_ref(), prefix, "", true, true).map_err(|e| {
            if e.className() == "java.io.IOException" {
                IOUtilError::sam("Exception creating temporary directory.")
                    .caused(io::Error::other(e))
            } else {
                e
            }
        })
    }
    pub fn basename(path: impl AsRef<Path>) -> String {
        let mut name = filename(path.as_ref());
        if let Some(i) = name.rfind('.').filter(|&i| i > 0) {
            name.truncate(i);
        }
        name
    }
    pub fn fileSuffix(path: impl AsRef<Path>) -> Option<String> {
        let name = filename(path.as_ref());
        name.rfind('.')
            .filter(|&i| i > 0)
            .map(|i| name[i..].to_owned())
    }
    pub fn makeFileNameSafe(input: &str) -> String {
        java_trim(input)
            .chars()
            .map(|c| {
                if matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}')
                    || "!\"#$%&'()*/:;<=>?@[]\\^\u{60}{|}~".contains(c)
                {
                    '_'
                } else {
                    c
                }
            })
            .collect()
    }
    pub fn addExtension(path: impl AsRef<Path>, extension: &str) -> PathBuf {
        let path = path.as_ref();
        let mut name = path.file_name().unwrap_or_default().to_owned();
        name.push(extension);
        path.with_file_name(name)
    }
    pub fn getFullCanonicalPath(path: impl AsRef<Path>) -> Result<String> {
        let path = path.as_ref();
        let full = canonical_path(path).map_err(|e| {
            IOUtilError::runtime(format!(
                "Error getting full canonical path for {}: {e}",
                path.display()
            ))
            .caused(e)
        })?;
        if full.parent().is_none() {
            return Ok(String::new());
        }
        Ok(full.to_string_lossy().into_owned())
    }
    pub fn readFully(input: impl Read) -> Result<String> {
        let mut reader = BufferedLineReader::new(input);
        let mut text = String::with_capacity(512);
        while let Some(line) = reader
            .readLine()
            .map_err(|e| IOUtilError::runtime("Error reading stream").caused(e))?
        {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&line);
        }
        Ok(text)
    }
    pub fn readLines(path: impl AsRef<Path>) -> Result<IterableOnceIterator<IOUtilLines>> {
        let mut reader = BufferedLineReader::new(Self::openFileForBufferedReading(path)?);
        let next = reader
            .readLine()
            .map_err(|e| IOUtilError::runtime(e.to_string()).caused(e))?;
        Ok(IterableOnceIterator::fromDelegate(
            DelegatingIterator::fromCloseable(IOUtilLines { reader, next }),
        ))
    }
    pub fn slurpLinesFile(path: impl AsRef<Path>) -> Result<Vec<String>> {
        Self::slurpLines(File::open(path)?)
    }
    pub fn slurpLines(input: impl Read) -> Result<Vec<String>> {
        let raw = Self::slurp(input)?;
        // Scanner skips one leading delimiter, then keeps empty tokens
        // between adjacent delimiters. CRLF is a single delimiter.
        let mut lines = Vec::new();
        let mut chars = raw.char_indices().peekable();
        let mut start = 0;
        while let Some((i, c)) = chars.next() {
            if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}' | '\u{85}') {
                if i != 0 {
                    lines.push(raw[start..i].to_owned());
                }
                start = i + c.len_utf8();
                if c == '\r' && chars.next_if(|x| x.1 == '\n').is_some() {
                    start += 1;
                }
            }
        }
        if start < raw.len() {
            lines.push(raw[start..].to_owned());
        }
        Ok(lines)
    }
    pub fn slurpFile(path: impl AsRef<Path>) -> Result<String> {
        Self::slurp(File::open(path)?)
    }
    pub fn slurp(input: impl Read) -> Result<String> {
        Self::slurpWithDecoder(input, |raw| String::from_utf8_lossy(raw).into_owned())
    }
    pub fn slurpWithDecoder(
        mut input: impl Read,
        decode: impl FnOnce(&[u8]) -> String,
    ) -> Result<String> {
        let mut raw = Vec::new();
        input.read_to_end(&mut raw)?;
        Ok(decode(&raw))
    }
    pub fn unrollFiles(
        inputs: impl IntoIterator<Item = impl AsRef<Path>>,
        extensions: &[&str],
    ) -> Result<Vec<PathBuf>> {
        Self::unrollPaths(inputs, extensions)
    }
    pub fn unrollPaths(
        inputs: impl IntoIterator<Item = impl AsRef<Path>>,
        extensions: &[&str],
    ) -> Result<Vec<PathBuf>> {
        if extensions.is_empty() {
            return Err(IOUtilError::argument(
                "Must provide at least one extension.",
            ));
        }
        let mut stack = Self::filesToPaths(inputs);
        let mut output = Vec::new();
        while let Some(p) = stack.pop() {
            let name = filename(&p);
            if extensions.iter().any(|s| name.ends_with(s)) {
                output.push(p);
                continue;
            }
            let mut file = File::open(&p).map_err(|e| {
                IOUtilError::argument(format!("had trouble reading from {}", uri(&p)))
                    .caused(Self::unopened(&p)(e))
            })?;
            // The stream of the lines throws unchecked exceptions.
            let mut content = Vec::new();
            file.read_to_end(&mut content).map_err(|e| {
                let message = format!("java.io.IOException: {}", Self::osReason(&e));
                IOUtilError::new("java.io.UncheckedIOException", message).caused(e)
            })?;
            let content = String::from_utf8(content).map_err(malformed_text)?;
            for line in content
                .split(['\r', '\n'])
                .map(java_trim)
                .filter(|s| !s.is_empty())
            {
                stack.push(Self::getPath(line)?);
            }
        }
        output.reverse();
        Ok(output)
    }

    /// Recognize URL schemes handled by the standard JDK handlers, without
    /// trying to connect. Custom JVM URL stream handlers are not consulted.
    pub fn isUrl(input: &str) -> bool {
        let raw = java_trim(input);
        let raw = if raw.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("url:")) {
            java_trim(&raw[4..])
        } else {
            raw
        };
        let Some((scheme, rest)) = raw.split_once(':') else {
            return false;
        };
        match scheme.to_ascii_lowercase().as_str() {
            "http" | "https" | "ftp" | "file" | "jrt" => {
                if let Some(net) = rest.strip_prefix("//") {
                    let auth = net
                        .split(['/', '?', '#'])
                        .next()
                        .unwrap_or_default()
                        .rsplit('@')
                        .next()
                        .unwrap_or_default();
                    let host = if let Some(ip) = auth.strip_prefix('[') {
                        let Some((ip, tail)) = ip.split_once(']') else {
                            return false;
                        };
                        if ip
                            .split('%')
                            .next()
                            .unwrap_or("")
                            .parse::<std::net::Ipv6Addr>()
                            .is_err()
                        {
                            return false;
                        }
                        tail
                    } else {
                        auth
                    };
                    if let Some((_, port)) = host.split_once(':') {
                        if !port.is_empty() && !port.parse::<i32>().is_ok_and(|p| p >= -1) {
                            return false;
                        }
                    }
                }
                true
            }
            "jar" => rest.split_once("!/").is_some_and(|(url, _)| {
                !url.to_ascii_lowercase().starts_with("jar:") && Self::isUrl(url)
            }),
            "mailto" => !rest.trim().is_empty(),
            _ => false,
        }
    }
    pub fn hasScheme(value: &str) -> bool {
        value.contains(':') && HtsPath::new(value).is_ok_and(|p| p.getURI() == value)
    }
    pub fn getPath(value: &str) -> Result<PathBuf> {
        // URI.create precedes even the plain local Paths.get overload.
        let fail = |issue: &str, i: usize| {
            let index = value[..i].encode_utf16().count();
            let message = format!("{issue} at index {index}: {value}");
            let cause = IOUtilError::new("java.net.URISyntaxException", message.as_str());
            Err(IOUtilError::argument(message).caused(io::Error::other(cause)))
        };
        let scheme = value
            .split_once(':')
            .filter(|(s, _)| !s.contains(['/', '?', '#']));
        let start = scheme.map_or(0, |(scheme, _)| scheme.len() + 1);
        if let Some((scheme, rest)) = scheme {
            if scheme.is_empty() {
                return fail("Expected scheme name", 0);
            }
            if let Some((i, _)) = scheme.char_indices().find(|&(i, c)| {
                !(c.is_ascii_alphabetic() || i > 0 && (c.is_ascii_digit() || "+-.".contains(c)))
            }) {
                return fail("Illegal character in scheme name", i);
            }
            if rest.is_empty() || rest.starts_with('#') {
                return fail("Expected scheme-specific part", start);
            }
        }
        let rest = &value[start..];
        // Brackets may stand in a query, a fragment and an opaque part, and around the host.
        let mut path = match rest.strip_prefix("//") {
            Some("") => return fail("Expected authority", value.len()),
            Some(rest) => {
                let from = start + 2;
                let to = from + rest.find(['/', '?', '#']).unwrap_or(rest.len());
                let authority = &value[from..to];
                let host = authority
                    .rsplit_once('@')
                    .map_or(authority, |(_, host)| host);
                let address = host.strip_prefix('[').and_then(|h| h.split_once(']'));
                // A zone may follow the address.
                let address = address.map(|(ip, _)| ip.split_once('%').map_or(ip, |(ip, _)| ip));
                if let Some(i) = authority.find(['[', ']']) {
                    if address.is_none_or(|ip| ip.parse::<Ipv6Addr>().is_err()) {
                        return fail("Illegal character in hostname", from + i);
                    }
                }
                to..value.len()
            }
            None if scheme.is_none() || rest.starts_with('/') => start..value.len(),
            None => 0..0,
        };
        let opaque = scheme.is_some() && !rest.starts_with('/');
        let mut section = if opaque { "opaque part" } else { "path" };
        for (i, c) in value.char_indices() {
            if c == '%'
                && !value
                    .as_bytes()
                    .get(i + 1..i + 3)
                    .is_some_and(|p| p.iter().all(u8::is_ascii_hexdigit))
            {
                return fail("Malformed escape pair", i);
            }
            match (c, section) {
                ('#', "path" | "query" | "opaque part") => section = "fragment",
                ('?', "path") => section = "query",
                _ => {}
            }
            if section != "path" {
                path.end = path.end.min(i);
            }
            if c.is_whitespace()
                || c.is_control()
                || matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '\u{60}')
                || matches!(c, '[' | ']') && path.contains(&i)
                || c == '#' && value[..i].contains('#')
            {
                return fail(&format!("Illegal character in {section}"), i);
            }
        }
        let path =
            HtsPath::new(value).map_err(|e| IOUtilError::new(e.className(), e.getMessage()))?;
        let local = path.toPath().map_err(|e| {
            if e.className() == "java.nio.file.FileSystemNotFoundException" {
                IOUtilError::new(
                    "java.nio.file.ProviderNotFoundException",
                    format!("Provider \"{}\" not found", path.getScheme()),
                )
            } else {
                IOUtilError::new(e.className(), e.getMessage())
            }
        })?;
        // Paths.get has the same rule for separators as java.io.File.
        Ok(Self::filePath(local))
    }
    pub fn getPaths(inputs: impl IntoIterator<Item = impl AsRef<str>>) -> Result<Vec<PathBuf>> {
        inputs
            .into_iter()
            .map(|s| Self::getPath(s.as_ref()))
            .collect()
    }
    pub fn toPath(path: Option<&Path>) -> Option<PathBuf> {
        path.map(Path::to_owned)
    }
    pub fn filesToPaths(paths: impl IntoIterator<Item = impl AsRef<Path>>) -> Vec<PathBuf> {
        paths.into_iter().map(|p| p.as_ref().to_owned()).collect()
    }
    pub fn hasGzipFileExtension(path: impl AsRef<Path>) -> bool {
        let name = filename(path.as_ref());
        [".gz", ".gzip", ".bfq"].iter().any(|s| name.ends_with(s))
    }
    pub fn hasBlockCompressedExtension(name: &str) -> bool {
        let name = if name.starts_with("http://") || name.starts_with("https://") {
            name.split_once('?').map_or(name, |(base, _)| base)
        } else {
            name
        };
        let lower = name.to_lowercase();
        Ext::BLOCK_COMPRESSED
            .iter()
            .any(|suffix| lower.ends_with(suffix))
    }
    pub fn hasBlockCompressedExtensionPath(path: impl AsRef<Path>) -> bool {
        Self::hasBlockCompressedExtension(&filename(path.as_ref()))
    }
    pub fn hasBlockCompressedExtensionURI(path: &dyn IOPath) -> bool {
        path.getURIPath()
            .is_some_and(Self::hasBlockCompressedExtension)
    }
    pub fn isBlockCompressed(path: impl AsRef<Path>) -> Result<bool> {
        Self::isBlockCompressedWithExtension(path, false)
    }
    pub fn isBlockCompressedWithExtension(path: impl AsRef<Path>, check: bool) -> Result<bool> {
        let path = path.as_ref();
        if check && !Self::hasBlockCompressedExtensionPath(path) {
            return Ok(false);
        }
        let mut header = Vec::with_capacity(BlockCompressedStreamConstants::BLOCK_HEADER_LENGTH);
        File::open(path)?
            .take(BlockCompressedStreamConstants::BLOCK_HEADER_LENGTH as u64)
            .read_to_end(&mut header)?;
        Ok(BlockCompressedInputStream::isValidFile(
            &mut CRAMByteReader::new(header),
        )?)
    }
    pub fn isGZIPInputStream(input: &mut (impl CramInput + ?Sized)) -> Result<bool> {
        if !input.mark_supported() {
            return Err(IOUtilError::argument(
                "isGZIPInputStream() : Cannot test a stream that doesn't support marking.",
            ));
        }
        input.mark_input(Self::GZIP_HEADER_READ_LENGTH)?;
        let valid = super::is_gzip(BufReader::new(Input(&mut *input)));
        input.reset_input().map_err(|e| {
            IOUtilError::state("isGZIPInputStream(): Could not reset stream.").caused(e)
        })?;
        Ok(valid)
    }
}
struct Input<'a, T: ?Sized>(&'a mut T);
impl<T: CramInput + ?Sized> Read for Input<'_, T> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        Ok(self.0.read_bytes(dst)?.max(0) as usize)
    }
}
/// `BufferedOutputStream` over a file: what it holds back is lost unless somebody flushes or closes
/// it (rule O1 of java-behavior/docs/stream_buffering.md).
pub(crate) struct BufferedFile(Option<BufWriter<File>>);

impl BufferedFile {
    pub(crate) fn new(file: File, buffer: usize) -> Self {
        Self(Some(BufWriter::with_capacity(buffer, file)))
    }
    pub(crate) fn writer(&mut self) -> &mut BufWriter<File> {
        self.0.as_mut().expect("open file")
    }
}

impl Write for BufferedFile {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.writer().write(data)
    }
    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        self.writer().write_all(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer().flush()
    }
}

impl Drop for BufferedFile {
    fn drop(&mut self) {
        // Dropping a BufWriter normally flushes it, publishing an extra
        // prefix if a caller abandoned the writer after a failure.
        if let Some(out) = self.0.take() {
            drop(out.into_parts());
        }
    }
}

fn read_failure(path: &Path) -> impl FnOnce(io::Error) -> IOUtilError + '_ {
    move |e| IOUtilError::sam(format!("Error opening file: {}", path.display())).caused(e)
}
fn write_failure(path: &Path) -> impl FnOnce(io::Error) -> IOUtilError + '_ {
    move |e| IOUtilError::sam(format!("Error opening file for writing: {}", uri(path))).caused(e)
}
fn options(append: bool) -> OpenOptions {
    let mut options = OpenOptions::new();
    if append {
        options.append(true);
    } else {
        options.write(true).create(true).truncate(true);
    }
    options
}
fn filename(path: &Path) -> String {
    path.to_string_lossy()
        .trim_end_matches(std::path::MAIN_SEPARATOR)
        .rsplit(std::path::MAIN_SEPARATOR)
        .next()
        .unwrap_or_default()
        .to_string()
}
fn file_size(path: &Path) -> i64 {
    path.metadata().map_or(0, |m| m.len() as i64)
}
fn nonnull(path: Option<&Path>) -> Result<&Path> {
    path.ok_or_else(|| IOUtilError::argument("Cannot check readability of null file."))
}
/// An empty `java.nio.file.Path` is the working directory. An empty `java.io.File` does not exist.
fn nio(path: &Path) -> &Path {
    if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    }
}
fn absolute(path: &Path) -> PathBuf {
    IOUtil::absolutePath(path).unwrap_or_else(|_| path.to_owned())
}
fn uri(path: &Path) -> String {
    let path = absolute(path);
    let raw = path.to_string_lossy();
    HtsPath::new(&raw).map_or_else(|_| format!("file://{raw}"), |p| p.getURI().to_owned())
}
fn canonical_path(input: &Path) -> io::Result<PathBuf> {
    let mut full = PathBuf::new();
    for part in absolute(input).components() {
        match part {
            Component::CurDir => continue,
            Component::ParentDir => {
                full.pop();
            }
            _ => {
                full.push(part);
                match full.canonicalize() {
                    Ok(path) => full = path,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                        ) => {}
                    Err(e) => return Err(e),
                }
            }
        }
    }
    Ok(full)
}
fn remove_one(path: &Path) -> bool {
    if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        fs::remove_dir(path).is_ok()
    } else {
        fs::remove_file(path).is_ok()
    }
}
#[cfg(unix)]
fn user_name() -> std::ffi::OsString {
    use nix::unistd::{Uid, User};
    use std::{ffi::OsString, sync::OnceLock};

    // The JVM takes user.name from the real uid, not from the environment.
    static NAME: OnceLock<OsString> = OnceLock::new();
    NAME.get_or_init(|| {
        User::from_uid(Uid::current())
            .ok()
            .flatten()
            .map(|user| user.name)
            .filter(|name| !name.is_empty())
            .map_or_else(|| OsString::from("?"), OsString::from)
    })
    .clone()
}
#[cfg(not(unix))]
fn user_name() -> std::ffi::OsString {
    env::var_os("USER")
        .or_else(|| env::var_os("USERNAME"))
        .unwrap_or_default()
}
// Unix File and Path fold repeated slashes and remove a trailing slash,
// without resolving "." or ".." or consulting the filesystem.
fn normalize_tmp_dir(path: PathBuf) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = path.into_os_string().into_vec();
        bytes.dedup_by(|a, b| *a == b'/' && *b == b'/');
        if bytes.len() > 1 && bytes.last() == Some(&b'/') {
            bytes.pop();
        }
        std::ffi::OsString::from_vec(bytes).into()
    }
    #[cfg(not(unix))]
    path
}
#[cfg(unix)]
fn access(path: &Path, write: bool) -> bool {
    use rustix::fs::{access, Access};
    access(
        path,
        if write {
            Access::WRITE_OK
        } else {
            Access::READ_OK
        },
    )
    .is_ok()
}
#[cfg(not(unix))]
fn access(path: &Path, write: bool) -> bool {
    path.metadata()
        .is_ok_and(|m| !write || !m.permissions().readonly())
}
#[cfg(unix)]
pub(super) fn available_space(path: &Path) -> io::Result<i64> {
    let info = rustix::fs::statvfs(path)?;
    let bytes = u128::from(info.f_bavail) * u128::from(info.f_frsize);
    Ok(i64::try_from(bytes).unwrap_or(i64::MAX))
}
#[cfg(not(unix))]
pub(super) fn available_space(_: &Path) -> io::Result<i64> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Supply a space provider on this platform",
    ))
}
fn temp_entry(
    dir: &Path,
    prefix: &str,
    suffix: &str,
    directory: bool,
    private: bool,
) -> Result<PathBuf> {
    use std::{collections::hash_map::RandomState, hash::BuildHasher};
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let random = RandomState::new();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    for _ in 0..128 {
        let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
        let id = random.hash_one((std::process::id(), now, seq));
        let name = format!("{prefix}{id}{suffix}");
        if name.contains(std::path::MAIN_SEPARATOR) || name.contains('\0') {
            return Err(IOUtilError::argument("Invalid prefix or suffix"));
        }
        let path = dir.join(name);
        let result = if directory {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&path)
        } else {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            if private {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            #[cfg(not(unix))]
            let _ = private;
            options.open(&path).map(drop)
        };
        match result {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Failed to create unique temporary path",
    )
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_no_uri_has_no_path() {
        for (name, issue) in [
            ("a[1].bam", "Illegal character in path at index 1"),
            ("file:/x]", "Illegal character in path at index 7"),
            ("//", "Expected authority at index 2"),
            ("//a[b", "Illegal character in hostname at index 3"),
            (":a b", "Expected scheme name at index 0"),
            ("a:#b", "Expected scheme-specific part at index 2"),
            ("a?b c", "Illegal character in query at index 3"),
            ("ab:c?d e", "Illegal character in opaque part at index 6"),
            ("ab:c#d e", "Illegal character in fragment at index 6"),
        ] {
            let error = IOUtil::getPath(name).unwrap_err();
            assert_eq!(error.className(), "java.lang.IllegalArgumentException");
            assert_eq!(error.getMessage(), format!("{issue}: {name}"));
            // URI.create gives the exception of the constructor as the cause.
            let cause = error.getCause().unwrap().get_ref().unwrap();
            let cause = cause.downcast_ref::<IOUtilError>().unwrap();
            assert_eq!(cause.className(), "java.net.URISyntaxException");
            assert_eq!(cause.getMessage(), error.getMessage());
        }
        // Brackets may stand in a query and around an address.
        for name in ["a?b[1]", "a#[1]", "//[::1]/a", "a%5B1%5D.bam"] {
            assert!(IOUtil::getPath(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn bulk_output_takes_pieces_only_for_a_file() {
        let name = format!("ruhtsjdk-bulk-{}.txt.gz", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::os::unix::fs::symlink("/dev/null", &path).unwrap();
        let device = IOUtil::openFileForBulkWriting(&path).unwrap();
        assert!(matches!(device.get_ref().0, Some(Output::Gzip(_))));
        drop(device);
        std::fs::remove_file(&path).unwrap();
        // A writer that is given up leaves an incomplete member, a dropped one completes it.
        for (abort, length) in [(true, 3 << 18), (false, (3 << 18) + 99)] {
            let mut out = IOUtil::openFileForBulkWriting(&path).unwrap();
            assert!(matches!(out.get_ref().0, Some(Output::Pieces(_))));
            out.write_all(&vec![b'a'; (3 << 18) + 99]).unwrap();
            out.flush().unwrap();
            if abort {
                out.get_mut().abort();
            }
            drop(out);
            let mut text = Vec::new();
            let result = IOUtil::openFileForReading(&path)
                .unwrap()
                .read_to_end(&mut text);
            assert_eq!((result.is_err(), text.len()), (abort, length));
        }
        std::fs::remove_file(path).unwrap();
    }
}
