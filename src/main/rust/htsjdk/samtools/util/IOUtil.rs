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
    nio::DeleteOnExitPathHook, BlockCompressedInputStream, BlockCompressedStreamConstants,
    BufferedLineReader, CloseableIterator, CustomGzipOutputStream, DelegatingIterator,
    FileExtensions as Ext, IterableOnceIterator, Md5CalculatingOutputStream,
};
use crate::htsjdk::{
    io::{HtsPath, IOPath},
    samtools::{
        cram::io::{CRAMByteReader, CramInput},
        seekablestream::{SeekableBufferedStream, SeekableFileStream, SeekableStream},
        Defaults,
    },
};
use flate2::{bufread::DeflateDecoder, CrcReader};
use std::{
    env, fmt,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicI32, AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// Whole paths for the single-path and collection overloads of IOUtil.
/// A borrowed Path implements IntoIterator over its components. It must
/// always be treated as a single target, even for a relative path.
pub trait DeleteTargets<Kind: ?Sized> {
    fn for_each_target(self, visit: impl FnMut(&Path));
}

impl<P: AsRef<Path>> DeleteTargets<Path> for P {
    fn for_each_target(self, mut visit: impl FnMut(&Path)) {
        visit(self.as_ref());
    }
}

impl<P: AsRef<Path>, V: AsRef<[P]> + IntoIterator> DeleteTargets<[P]> for V {
    fn for_each_target(self, mut visit: impl FnMut(&Path)) {
        for path in self.as_ref() {
            visit(path.as_ref());
        }
    }
}

impl<I: Iterator> DeleteTargets<()> for I
where
    I::Item: AsRef<Path>,
{
    fn for_each_target(self, mut visit: impl FnMut(&Path)) {
        for path in self {
            visit(path.as_ref());
        }
    }
}

static LEVEL: AtomicI32 = AtomicI32::new(Defaults::COMPRESSION_LEVEL);
const BUFFER: usize = Defaults::NON_ZERO_BUFFER_SIZE as usize;
type Result<T> = std::result::Result<T, IOUtilError>;

#[derive(Debug)]
pub struct IOUtilError {
    class: &'static str,
    message: String,
    cause: Option<io::Error>,
}
impl IOUtilError {
    fn new(class: &'static str, message: impl Into<String>) -> Self {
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
}
/// An explicitly closable output stream. Closing a gzip stream writes its trailer.
pub struct IOUtilOutput(Option<Output>);
impl IOUtilOutput {
    /// Release the output without completing a partial gzip member.
    pub fn abort(&mut self) {
        if let Some(Output::Gzip(mut gzip)) = self.0.take() {
            gzip.abort();
        }
    }
    fn writer(&mut self) -> io::Result<&mut dyn Write> {
        match self.0.as_mut() {
            Some(Output::File(f)) => Ok(f),
            Some(Output::Gzip(g)) => Ok(g.as_mut()),
            None => Err(io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed")),
        }
    }
    pub fn close(&mut self) -> io::Result<()> {
        match self.0.take() {
            Some(Output::File(mut f)) => f.flush(),
            Some(Output::Gzip(mut g)) => g.close(),
            None => Ok(()),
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
    reader: BufferedLineReader<Box<dyn Read>>,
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

pub struct IOUtil;
impl IOUtil {
    // File constructors normalize separators without resolving dot components.
    pub(crate) fn java_file(path: &Path) -> PathBuf {
        normalize_java_file(path.to_owned())
    }

    pub(crate) fn file_absolute_path(file: &Path) -> PathBuf {
        absolute(file)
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
            Self::assertFileIsReadable(input)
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
        let p = nonnull(path)?;
        let reason = match p.metadata() {
            Err(_) => "Cannot read non-existent file: ",
            Ok(meta) if meta.is_dir() => "Cannot read file because it is a directory: ",
            Ok(_) if !access(p, false) => "File exists but is not readable: ",
            Ok(_) => return Ok(()),
        };
        Err(IOUtilError::sam(format!("{reason}{}", uri(p))))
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
        let file = normalize_java_file(nonnull(path)?.to_owned());
        let p = file.as_path();
        let full = absolute(p);
        if !p.exists() {
            let parent = java_file_parent(&full);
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
        let p = nonnull(path)?;
        let reason = if !p.exists() {
            "Directory does not exist: "
        } else if !p.is_dir() {
            "Cannot write to directory because it is not a directory: "
        } else if !access(p, true) {
            "Directory exists but is not writable: "
        } else {
            return Ok(());
        };
        Err(IOUtilError::sam(format!("{reason}{}", uri(p))))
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

    fn osReason(error: &io::Error) -> String {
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
        let message = format!(
            "java.io.FileNotFoundException: {} ({})",
            path.display(),
            Self::osReason(&error)
        );
        io::Error::new(
            error.kind(),
            super::RuntimeIOException::withMessageAndCause(message, error),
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
            Ok(Box::new(File::open(path).map_err(read_failure(path))?))
        }
    }
    pub fn openGzipFileForReading(path: impl AsRef<Path>) -> Result<Box<dyn Read>> {
        Self::open_gzip(path.as_ref(), false)
    }
    pub(in crate::htsjdk::samtools) fn open_gzip(
        path: &Path,
        sequential: bool,
    ) -> Result<Box<dyn Read>> {
        let file = File::open(path).map_err(read_failure(path))?;
        // Only read ahead on long, sequential, regular files. Keep the
        // default refill size for stream probes and general IOUtil callers.
        const READ_AHEAD: usize = 128 * 1024;
        let input = if sequential
            && file
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() >= READ_AHEAD as u64)
        {
            BufReader::with_capacity(READ_AHEAD, file)
        } else {
            BufReader::new(file)
        };
        let reader = GzipInput::new(input).map_err(read_failure(path))?;
        Ok(Box::new(reader))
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
                options.open(path).map_err(write_failure(path))?,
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
        let path = path.as_ref();
        let file = options.open(path).map_err(write_failure(path))?;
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
        Ok(Self::toBufferedStream(Self::openFileForReading(path)?))
    }
    /// Buffer compressed regular files for a complete sequential pass.
    /// Stream inputs and small files keep the default read-ahead policy.
    pub fn openFileForSequentialReading(path: impl AsRef<Path>) -> Result<BufReader<Box<dyn Read>>> {
        let path = path.as_ref();
        if Self::hasGzipFileExtension(path) {
            return Ok(Self::toBufferedStream(Self::open_gzip(path, true)?));
        }
        Self::openFileForBufferedReading(path)
    }
    pub fn openFileForBufferedUtf8Reading(
        path: impl AsRef<Path>,
    ) -> Result<BufReader<Box<dyn Read>>> {
        Ok(BufReader::with_capacity(
            8192,
            Self::openFileForReading(path)?,
        ))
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
    /// Accept a single file, a slice-like collection, or an iterator.
    pub fn deleteFiles<K: ?Sized>(paths: impl DeleteTargets<K>) {
        Self::deletePaths(paths)
    }
    /// Pass other collections via iter() or into_iter().
    pub fn deletePaths<K: ?Sized>(paths: impl DeleteTargets<K>) {
        paths.for_each_target(|path| Self::deletePath(path));
    }
    pub fn deletePath(path: impl AsRef<Path>) {
        let path = path.as_ref();
        if !remove_one(path) {
            eprintln!("Could not delete file {}", path.display());
        }
    }
    /// A native caller supplies a compiled pattern's whole-filename match
    /// operation. Directory iteration order and a null listing are preserved.
    pub fn getFilesMatchingRegexp(
        directory: impl AsRef<Path>,
        mut matches: impl FnMut(&str) -> bool,
    ) -> Option<Vec<PathBuf>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(Self::java_file(directory.as_ref())).ok()? {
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
        let path = Self::java_file(path.as_ref());
        #[cfg(unix)]
        {
            delete_visitor::walk(&path)
        }
        #[cfg(not(unix))]
        {
            let result = match path.symlink_metadata() {
                Ok(m) if m.is_dir() => fs::remove_dir_all(&path),
                Ok(_) => fs::remove_file(&path),
                Err(e) => Err(e),
            };
            result.map_err(|e| delete_failure(&path, e))
        }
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
            normalize_java_file(base)
        } else {
            normalize_java_file(base.join(name))
        }
    }
    pub fn getDefaultTmpDirPath() -> PathBuf {
        // Path.endsWith("/" + user) compares the whole normalized path
        // because the suffix is absolute. Literal "." components survive.
        let base = normalize_java_file(env::temp_dir());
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
        let mut reader = BufferedLineReader::new(Self::openFileForReading(path)?);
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
        let mut lines = Vec::new();
        let mut token = String::new();
        let mut keep = 0;
        let mut previous = None;
        // Scanner starts with 1024 UTF-16 units. A refill keeps the current
        // token or pending delimiter, growing only if no space can be freed.
        let (mut capacity, mut used, mut consumed) = (1024usize, 0, 0);
        scanner_utf8(input, |text| {
            let mut refill = true;
            for c in text.chars() {
                if used >= capacity {
                    if consumed == 0 {
                        capacity *= 2;
                    }
                    used -= consumed;
                    consumed = 0;
                    refill = true;
                }
                let cr = previous == Some('\r');
                if c == '\n' && cr {
                    // Treat CRLF as one delimiter, even across refills.
                } else if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}' | '\u{85}') {
                    consumed = used;
                    if previous.is_some() {
                        // hasNext skips a delimiter at the end of a refill.
                        // Empty tokens between successive such reads survive
                        // only if a later token is found. A CR needs lookahead.
                        if !token.is_empty() || !refill || cr {
                            keep = lines.len() + 1;
                        }
                        lines.push(std::mem::take(&mut token));
                    }
                } else {
                    if token.is_empty() {
                        consumed = used;
                    }
                    token.push(c);
                }
                used += c.len_utf16();
                previous = Some(c);
                refill = false;
            }
        });
        if token.is_empty() {
            lines.truncate(keep);
        } else {
            lines.push(token);
        }
        Ok(lines)
    }
    pub fn slurpFile(path: impl AsRef<Path>) -> Result<String> {
        Self::slurp(File::open(path)?)
    }
    pub fn slurp(input: impl Read) -> Result<String> {
        let mut text = String::new();
        scanner_utf8(input, |s| text.push_str(s));
        Ok(text)
    }
    pub fn slurpWithDecoder(
        mut input: impl Read,
        decode: impl FnOnce(&[u8]) -> String,
    ) -> Result<String> {
        let mut raw = Vec::new();
        // Scanner treats an IOException as the end of the available input.
        let _ = input.read_to_end(&mut raw);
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
            let content = fs::read_to_string(&p).map_err(|e| {
                IOUtilError::argument(format!("had trouble reading from {}", uri(&p))).caused(e)
            })?;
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
        let mut section = "path";
        for (i, c) in value.char_indices() {
            let issue = if c == '%'
                && !value
                    .as_bytes()
                    .get(i + 1..i + 3)
                    .is_some_and(|p| p.iter().all(u8::is_ascii_hexdigit))
            {
                Some("Malformed escape pair".to_string())
            } else if c.is_whitespace()
                || c.is_control()
                || matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '\u{60}')
                || c == '#' && section == "fragment"
            {
                Some(format!("Illegal character in {section}"))
            } else {
                None
            };
            if let Some(issue) = issue {
                return Err(IOUtilError::argument(format!(
                    "{issue} at index {}: {value}",
                    value[..i].encode_utf16().count()
                )));
            }
            if c == '#' {
                section = "fragment";
            }
            if c == '?' && section == "path" {
                section = "query";
            }
        }
        if let Some((scheme, rest)) = value
            .split_once(':')
            .filter(|(s, _)| !s.contains(['/', '?', '#']))
        {
            if scheme.is_empty() {
                return Err(IOUtilError::argument(format!(
                    "Expected scheme name at index 0: {value}"
                )));
            }
            if let Some((i, _)) = scheme.char_indices().find(|&(i, c)| {
                !(c.is_ascii_alphabetic() || i > 0 && (c.is_ascii_digit() || "+-.".contains(c)))
            }) {
                return Err(IOUtilError::argument(format!(
                    "Illegal character in scheme name at index {i}: {value}"
                )));
            }
            if rest.is_empty() {
                return Err(IOUtilError::argument(format!(
                    "Expected scheme-specific part at index {}: {value}",
                    value.len()
                )));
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
        Ok(local.to_owned())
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
        let valid = GzipInput::new(BufReader::with_capacity(512, Input(&mut *input)))
            .and_then(|mut gzip| gzip.read(&mut [0u8]))
            .is_ok();
        input.reset_input().map_err(|e| {
            IOUtilError::state("isGZIPInputStream(): Could not reset stream.").caused(e)
        })?;
        Ok(valid)
    }
}
// GZIPInputStream accepts padding or a malformed next header after a complete
// member. A recognized header commits the reader to validating that member,
// including the DEFLATE stream, CRC32 and uncompressed size.
pub(crate) struct GzipInput<R: BufRead> {
    body: CrcReader<DeflateDecoder<R>>,
    finished: bool,
}

impl GzipInput<BufReader<File>> {
    pub(crate) fn for_probe(mut input: File) -> io::Result<Self> {
        use std::io::Seek;

        // GZIPInputStream starts its first 512-byte fill just after the
        // header. Avoid prefetching body bytes for fixed-length headers.
        let mut fixed = [0; 10];
        input.read_exact(&mut fixed)?;
        if fixed[3] & 0x1e == 0 {
            GzipInput::header(&mut fixed.as_slice())?;
        } else {
            // Buffer names and comments on seekable files to avoid a
            // system call per byte. Leave pipes and length-delimited
            // metadata at their exact read position without seeking.
            let buffered = fixed[3] & (8 | 16) != 0 && input.stream_position().is_ok();
            let mut tail = BufReader::with_capacity(if buffered { 512 } else { 1 }, &mut input);
            GzipInput::header(&mut fixed.as_slice().chain(&mut tail))?;
            let unread = tail.buffer().len() as i64;
            if unread > 0 {
                input.seek_relative(-unread)?;
            }
        }
        Ok(Self::from_body(BufReader::with_capacity(512, input)))
    }
}

impl<R: BufRead> GzipInput<R> {
    pub(crate) fn new(mut input: R) -> io::Result<Self> {
        Self::header(&mut input)?;
        Ok(Self::from_body(input))
    }

    fn from_body(input: R) -> Self {
        Self {
            body: CrcReader::new(DeflateDecoder::new(input)),
            finished: false,
        }
    }

    fn header(input: &mut R) -> io::Result<()> {
        let mut header = CrcReader::new(input);
        let mut fixed = [0; 10];
        header.read_exact(&mut fixed)?;
        if fixed[..3] != [0x1f, 0x8b, 8] {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid GZIP header",
            ));
        }
        // The JDK ignores reserved bits. Process optional fields in wire
        // order, without collecting arbitrary-length filenames or comments.
        let flags = fixed[3];
        if flags & 4 != 0 {
            let mut size = [0; 2];
            header.read_exact(&mut size)?;
            let n = u64::from(u16::from_le_bytes(size));
            if io::copy(&mut (&mut header).take(n), &mut io::sink())? != n {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        for bit in [8, 16] {
            if flags & bit != 0 {
                loop {
                    let bytes = header.fill_buf()?;
                    if bytes.is_empty() {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    if let Some(end) = memchr::memchr(0, bytes) {
                        header.consume(end + 1);
                        break;
                    }
                    let n = bytes.len();
                    header.consume(n);
                }
            }
        }
        if flags & 2 != 0 {
            let expected = header.crc().sum() as u16;
            let mut checksum = [0; 2];
            header.into_inner().read_exact(&mut checksum)?;
            if u16::from_le_bytes(checksum) != expected {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Corrupt GZIP header",
                ));
            }
        }
        Ok(())
    }
}

impl<R: BufRead> Read for GzipInput<R> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        while !self.finished && !dst.is_empty() {
            let n = self.body.read(dst)?;
            if n != 0 {
                return Ok(n);
            }
            let mut trailer = [0; 8];
            self.body.get_mut().get_mut().read_exact(&mut trailer)?;
            if trailer[..4] != self.body.crc().sum().to_le_bytes()
                || trailer[4..] != self.body.crc().amount().to_le_bytes()
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Corrupt GZIP trailer",
                ));
            }
            if Self::header(self.body.get_mut().get_mut()).is_err() {
                self.finished = true;
                break;
            }
            self.body.get_mut().reset_data();
            self.body.reset();
        }
        Ok(0)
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
fn read_failure(path: &Path) -> impl FnOnce(io::Error) -> IOUtilError + '_ {
    move |e| IOUtilError::sam(format!("Error opening file: {}", path.display())).caused(e)
}
fn write_failure(path: &Path) -> impl FnOnce(io::Error) -> IOUtilError + '_ {
    move |e| IOUtilError::sam(format!("Error opening file for writing: {}", uri(path))).caused(e)
}
// A Scanner reads decoded characters. On an I/O error it returns the
// complete prefix, without flushing a partial final character as it would
// at EOF. Java also delays replacing a surrogate prefix until byte three.
fn decoded_end(bytes: &[u8]) -> usize {
    let n = bytes.len();
    let tail = &bytes[n.saturating_sub(3)..];
    if let Some(i) = tail.iter().rposition(|b| b & 0xc0 != 0x80) {
        let suffix = &tail[i..];
        if matches!(suffix, [0xed, 0xa0..=0xbf])
            || std::str::from_utf8(suffix).is_err_and(|e| e.error_len().is_none())
        {
            return n - suffix.len();
        }
    }
    n
}

fn scanner_utf8(mut input: impl Read, mut accept: impl FnMut(&str)) {
    let mut buf = [0u8; 8192];
    let mut pending = 0;
    while let Ok(n) = input.read(&mut buf[pending..]) {
        let total = pending + n;
        let end = if n == 0 {
            total
        } else {
            decoded_end(&buf[..total])
        };
        if end > 0 {
            match std::str::from_utf8(&buf[..end]) {
                Ok(text) => accept(text),
                Err(_) => accept(&super::buffered_line_reader::decode_utf8(
                    buf[..end].to_owned(),
                )),
            }
        }
        if n == 0 {
            break;
        }
        pending = total - end;
        buf.copy_within(end..total, 0);
    }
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
fn java_trim(input: &str) -> &str {
    input.trim_matches(|c: char| c <= ' ')
}
fn file_size(path: &Path) -> i64 {
    path.metadata().map_or(0, |m| m.len() as i64)
}
fn nonnull(path: Option<&Path>) -> Result<&Path> {
    path.ok_or_else(|| IOUtilError::argument("Cannot check readability of null file."))
}
fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_owned();
    }
    let mut cwd = env::current_dir().unwrap_or_default();
    if !path.as_os_str().is_empty() {
        cwd.push(path);
    }
    cwd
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
fn delete_failure(path: &Path, error: io::Error) -> IOUtilError {
    let class = match error.kind() {
        io::ErrorKind::PermissionDenied => "AccessDeniedException",
        io::ErrorKind::NotFound => "NoSuchFileException",
        io::ErrorKind::DirectoryNotEmpty => "DirectoryNotEmptyException",
        _ => "FileSystemException",
    };
    let mut detail = format!("java.nio.file.{class}: {}", path.display());
    if class == "FileSystemException" {
        detail.push_str(": ");
        detail.push_str(&IOUtil::osReason(&error));
        #[cfg(unix)]
        if error.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) {
            detail.push_str(" or unable to access attributes of symbolic link");
        }
    }
    IOUtilError::runtime(detail).caused(error)
}

// Keep each parent open while walking its children. Resolve each child
// relative to that descriptor and never descend through a symbolic link.
#[cfg(unix)]
mod delete_visitor {
    use super::{delete_failure, Result};
    use rustix::{
        fd::BorrowedFd,
        fs::{openat, statat, unlinkat, AtFlags, Dir, FileType, Mode, OFlags, CWD},
        io::Errno,
    };
    use std::{
        ffi::OsStr,
        os::unix::ffi::OsStrExt,
        path::{Path, PathBuf},
    };

    struct Frame {
        path: PathBuf,
        children: Dir,
    }

    // The initial attribute lookup must fail for a missing input. Only
    // deleteIfExists tolerates an entry disappearing after the lookup.
    fn delete_if_exists(
        parent: BorrowedFd<'_>,
        name: &Path,
        flags: AtFlags,
    ) -> rustix::io::Result<()> {
        match unlinkat(parent, name, flags) {
            Err(Errno::NOENT) => Ok(()),
            result => result,
        }
    }

    fn visitFile(parent: BorrowedFd<'_>, name: &Path) -> rustix::io::Result<()> {
        delete_if_exists(parent, name, AtFlags::empty())
    }

    fn postVisitDirectory(parent: BorrowedFd<'_>, name: &Path) -> rustix::io::Result<()> {
        delete_if_exists(parent, name, AtFlags::REMOVEDIR)
    }

    fn visit(parent: BorrowedFd<'_>, name: &Path) -> rustix::io::Result<Option<Dir>> {
        let attrs = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(attrs.st_mode) != FileType::Directory {
            visitFile(parent, name)?;
            return Ok(None);
        }
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Dir::new(openat(parent, name, flags, Mode::empty())?).map(Some)
    }

    pub(super) fn walk(path: &Path) -> Result<()> {
        let Some(root) = visit(CWD, path).map_err(|e| delete_failure(path, e.into()))? else {
            return Ok(());
        };
        let mut stack = vec![Frame {
            path: path.to_owned(),
            children: root,
        }];
        while let Some(frame) = stack.last_mut() {
            // An enumeration failure aborts before the post-visit deletion.
            if let Some(entry) = frame.children.read() {
                let entry = entry.map_err(|e| delete_failure(&frame.path, e.into()))?;
                let raw = entry.file_name().to_bytes();
                if matches!(raw, b"." | b"..") {
                    continue;
                }
                let name = Path::new(OsStr::from_bytes(raw));
                let parent = frame
                    .children
                    .fd()
                    .map_err(|e| delete_failure(&frame.path, e.into()))?;
                // A directory entry that already identifies a regular file
                // needs no second lookup. unlinkat cannot descend into a
                // directory, even if the entry has since been replaced.
                if entry.file_type() == FileType::RegularFile {
                    visitFile(parent, name)
                        .map_err(|e| delete_failure(&frame.path.join(name), e.into()))?;
                    continue;
                }
                if let Some(children) = visit(parent, name)
                    .map_err(|e| delete_failure(&frame.path.join(name), e.into()))?
                {
                    let path = frame.path.join(name);
                    stack.push(Frame { path, children });
                }
            } else {
                let Frame { path, children } = stack.pop().expect("open directory");
                drop(children);
                let result = if let Some(parent) = stack.last() {
                    let name = path.file_name().expect("directory entry");
                    parent
                        .children
                        .fd()
                        .and_then(|fd| postVisitDirectory(fd, Path::new(name)))
                } else {
                    postVisitDirectory(CWD, &path)
                };
                result.map_err(|e| delete_failure(&path, e.into()))?;
            }
        }
        Ok(())
    }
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

    // OpenJDK initializes user.name from the real uid, not the environment.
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
// File.getParentFile splits on the last separator without resolving "."
// or "..". Path::parent skips trailing dots, so "existing-file/." can
// incorrectly pass the preflight check before another output is truncated.
#[cfg(unix)]
fn java_file_parent(full: &Path) -> &Path {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let bytes = full.as_os_str().as_bytes();
    let Some(end) = bytes.iter().rposition(|&b| b == b'/') else {
        return full;
    };
    Path::new(OsStr::from_bytes(&bytes[..end.max(1)]))
}
#[cfg(not(unix))]
fn java_file_parent(full: &Path) -> &Path {
    full.parent().unwrap_or(full)
}
// Unix File and Path fold repeated slashes and remove a trailing slash,
// without resolving "." or ".." or consulting the filesystem.
fn normalize_java_file(path: PathBuf) -> PathBuf {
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
