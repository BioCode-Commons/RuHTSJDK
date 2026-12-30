/*
 * The MIT License
 *
 * Copyright (c) 2016 The Broad Institute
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

//! SAM data and optional index resources. File and path sources are opened
//! on first access and share one cursor between the two stream views.
//!
//! URL resources use the installed SeekableStreamFactory on first access,
//! including HTTP(S), FTP and file URLs. htsget URIs are opened separately by
//! SamReaderFactory. Native stream labels replace JVM object identity strings.
//!
//! Use ofOwnedInputStream or ofOwnedSeekableStream for BAM data if the
//! reader factory will run BGZF decompression on a background thread.
//! Borrowed streams remain usable synchronously and for index lookups.
#![allow(non_snake_case)]

use super::seekablestream::{
    SeekableFileStream, SeekablePathStream, SeekableStream, SeekableStreamFactory,
};
use super::util::IOUtil;
use crate::htsjdk::io::{HtsPath, IOPath};
use std::{
    fmt,
    fs::File,
    io::{self, Read, Seek},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(non_camel_case_types)] // Preserve the names exposed by HTSJDK.
pub enum InputResourceType {
    FILE,
    PATH,
    URL,
    SEEKABLE_STREAM,
    INPUT_STREAM,
    HTSGET,
}
impl InputResourceType {
    pub const fn name(self) -> &'static str {
        match self {
            Self::FILE => "FILE",
            Self::PATH => "PATH",
            Self::URL => "URL",
            Self::SEEKABLE_STREAM => "SEEKABLE_STREAM",
            Self::INPUT_STREAM => "INPUT_STREAM",
            Self::HTSGET => "HTSGET",
        }
    }
}
impl fmt::Display for InputResourceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

type SeekInput<'a> = Box<dyn SeekableStream + 'a>;
type OwnedSeekInput = Box<dyn SeekableStream + Send>;
type OwnedInput = Box<dyn Read + Send>;
enum Cursor<'a> {
    Local(SeekInput<'a>),
    Owned(OwnedSeekInput),
}
impl<'a> Cursor<'a> {
    fn stream(&mut self) -> &mut (dyn SeekableStream + 'a) {
        match self {
            Self::Local(stream) => stream.as_mut(),
            Self::Owned(stream) => stream,
        }
    }
}
enum Input<'a> {
    Local(Box<dyn Read + 'a>),
    Owned(OwnedInput),
}

type PathOpener<'a> = Box<dyn Fn(&Path) -> io::Result<SeekablePathStream> + 'a>;

/// An individual data or index resource. A stream may borrow its source.
/// The two mutable accessors cannot be held simultaneously.
pub struct InputResource<'a> {
    kind: InputResourceType,
    label: String,
    path: Option<PathBuf>,
    opener: Option<PathOpener<'a>>,
    seekable: Option<Cursor<'a>>,
    input: Option<Input<'a>>,
}
impl fmt::Display for InputResource<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.kind, self.label)
    }
}

fn known_url(value: &str) -> bool {
    value.split_once(':').is_some_and(|(scheme, _)| {
        matches!(
            scheme.to_ascii_lowercase().as_str(),
            "file" | "http" | "https" | "ftp" | "jar" | "jrt"
        )
    })
}

fn file_url(path: &Path) -> Option<String> {
    use std::fmt::Write;
    let path = std::env::current_dir().ok()?.join(path);
    let mut result = String::from("file:");
    for &b in path.to_str()?.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/".contains(&b) {
            result.push(char::from(b));
        } else {
            write!(&mut result, "%{b:02X}").ok()?;
        }
    }
    if path.is_dir() && !result.ends_with('/') {
        result.push('/');
    }
    Some(result)
}

// A URI supplied as such goes through the local file provider. A URL
// only offers a path view when the same conversion succeeds. In particular,
// an authority, query or fragment must never become a local file name.
fn file_path(url: &str) -> io::Result<Option<PathBuf>> {
    if !url
        .split_once(':')
        .is_some_and(|(s, _)| s.eq_ignore_ascii_case("file"))
    {
        return Ok(None);
    }
    let invalid = |e| io::Error::new(io::ErrorKind::InvalidInput, e);
    let path = HtsPath::new(url).map_err(invalid)?;
    // HtsPath also accepts raw paths. This entry point requires a URI.
    if path.getURI() != url {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid file URI",
        ));
    }
    path.toPath().map(|p| Some(p.to_owned())).map_err(invalid)
}

fn url_form(mut value: String) -> String {
    if let Some(i) = value.find(':') {
        value[..i].make_ascii_lowercase();
    }
    if value == "file://" || (value.starts_with("file:///") && !value.starts_with("file:////")) {
        value.replace_range(5..7, "");
    }
    value
}

impl<'a> InputResource<'a> {
    fn named(kind: InputResourceType, label: String) -> Self {
        Self {
            kind,
            label,
            path: None,
            opener: None,
            seekable: None,
            input: None,
        }
    }
    fn local(kind: InputResourceType, path: PathBuf) -> Self {
        let mut resource = Self::named(kind, path.to_string_lossy().into_owned());
        resource.path = Some(path);
        resource
    }
    pub fn file(path: impl Into<PathBuf>) -> Self {
        Self::local(InputResourceType::FILE, IOUtil::java_file(&path.into()))
    }
    pub fn path(path: impl Into<PathBuf>) -> Self {
        Self::local(InputResourceType::PATH, IOUtil::java_file(&path.into()))
    }
    pub fn wrappedPath<C: Read + Seek + Send + 'static>(
        path: impl Into<PathBuf>,
        wrapper: impl Fn(File) -> io::Result<C> + 'a,
    ) -> Self {
        Self::path(path).wrap(wrapper)
    }
    fn wrap<C: Read + Seek + Send + 'static>(
        mut self,
        wrapper: impl Fn(File) -> io::Result<C> + 'a,
    ) -> Self {
        self.opener = Some(Box::new(move |path| {
            SeekablePathStream::withWrapper(path, &wrapper)
        }));
        self
    }
    pub fn url(value: impl Into<String>) -> Self {
        let label = url_form(value.into());
        let path = file_path(&label).ok().flatten();
        let mut resource = Self::named(InputResourceType::URL, label);
        resource.path = path;
        resource
    }
    pub fn inputStream(input: impl Read + 'a, label: impl Into<String>) -> Self {
        let mut resource = Self::named(InputResourceType::INPUT_STREAM, label.into());
        resource.input = Some(Input::Local(Box::new(input)));
        resource
    }
    pub fn seekableStream(stream: impl SeekableStream + 'a, label: impl Into<String>) -> Self {
        let mut resource = Self::named(InputResourceType::SEEKABLE_STREAM, label.into());
        resource.seekable = Some(Cursor::Local(Box::new(stream)));
        resource
    }
    pub fn ownedInputStream(input: impl Read + Send + 'static, label: impl Into<String>) -> Self {
        let mut resource = Self::named(InputResourceType::INPUT_STREAM, label.into());
        resource.input = Some(Input::Owned(Box::new(input)));
        resource
    }
    pub fn ownedSeekableStream(
        stream: impl SeekableStream + Send + 'static,
        label: impl Into<String>,
    ) -> Self {
        let mut resource = Self::named(InputResourceType::SEEKABLE_STREAM, label.into());
        resource.seekable = Some(Cursor::Owned(Box::new(stream)));
        resource
    }
    pub fn r#type(&self) -> InputResourceType {
        self.kind
    }
    pub fn asHtsgetURI(&self) -> Option<&str> {
        (self.kind == InputResourceType::HTSGET).then_some(self.label.as_str())
    }
    pub fn asFile(&self) -> Option<&Path> {
        match self.kind {
            InputResourceType::FILE => self.path.as_deref(),
            InputResourceType::PATH => {
                let path = self.path.as_deref()?;
                // A UnixPath created from an escaped URI can retain a
                // final decoded separator. Path.toFile drops it.
                #[cfg(unix)]
                {
                    use std::os::unix::ffi::OsStrExt;
                    if let Some(bytes) = path.as_os_str().as_bytes().strip_suffix(b"/") {
                        if !bytes.is_empty() {
                            return Some(Path::new(std::ffi::OsStr::from_bytes(bytes)));
                        }
                    }
                }
                Some(path)
            }
            _ => None,
        }
    }
    pub fn asPath(&self) -> Option<&Path> {
        self.path.as_deref()
    }
    pub fn asUrl(&self) -> Option<String> {
        match self.kind {
            InputResourceType::URL => Some(self.label.clone()),
            _ => file_url(self.asPath()?),
        }
    }
    // FileInputResource checks regularity on each acquisition. A previously
    // returned stream still refers to its own open handle if the name changes.
    fn non_regular_file(&self) -> Option<&Path> {
        if self.kind != InputResourceType::FILE {
            return None;
        }
        self.path
            .as_deref()
            .filter(|p| p.metadata().is_ok_and(|m| !m.is_file()))
    }
    fn file_input(path: &Path) -> io::Result<Input<'a>> {
        // On Unix opening a directory may succeed until the first read.
        // FileInputStream rejects one at construction.
        if path.is_dir() {
            return Err(IOUtil::fileStreamOpenFailure(
                path,
                io::Error::new(io::ErrorKind::IsADirectory, "Is a directory"),
            ));
        }
        Ok(Input::Owned(Box::new(File::open(path)?)))
    }
    fn open_seekable(&mut self) -> io::Result<()> {
        if self.seekable.is_some() {
            return Ok(());
        }
        if self.kind == InputResourceType::URL {
            // Resolve the factory at first use, then retain that exact cursor.
            // The optional owned hook keeps the built-in streams usable for
            // async BAM, without imposing Send on custom synchronous sources.
            let factory = SeekableStreamFactory::getInstance();
            let stream = match factory
                .getOwnedStreamForURL(&self.label)
                .map_err(io::Error::other)?
            {
                Some(s) => Cursor::Owned(s),
                None => Cursor::Local(
                    factory
                        .getStreamForURL(&self.label)
                        .map_err(io::Error::other)?,
                ),
            };
            self.seekable = Some(stream);
            return Ok(());
        }
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        if self.non_regular_file().is_some() {
            return Ok(());
        }
        self.seekable = Some(Cursor::Owned(if self.kind == InputResourceType::PATH {
            let stream = match &self.opener {
                Some(open) => open(path)?,
                None => SeekablePathStream::new(path)?,
            };
            Box::new(stream)
        } else {
            Box::new(SeekableFileStream::new(path)?)
        }));
        Ok(())
    }
    pub fn asUnbufferedSeekableStream(
        &mut self,
    ) -> io::Result<Option<&mut (dyn SeekableStream + 'a)>> {
        if self.seekable.is_some() && self.non_regular_file().is_some() {
            return Ok(None);
        }
        self.open_seekable()?;
        Ok(self.seekable.as_mut().map(Cursor::stream))
    }
    fn open_input(&mut self) -> io::Result<()> {
        if self.input.is_none() {
            self.open_seekable()?;
            if self.seekable.is_none() {
                if let Some(path) = &self.path {
                    self.input = Some(Self::file_input(path)?);
                }
            }
        }
        Ok(())
    }
    pub fn asUnbufferedInputStream(&mut self) -> io::Result<Option<&mut dyn Read>> {
        if self.kind == InputResourceType::FILE && self.seekable.is_some() {
            self.input = self.non_regular_file().map(Self::file_input).transpose()?;
        }
        self.open_input()?;
        if self.kind == InputResourceType::HTSGET {
            Ok(None)
        } else {
            Ok(Some(self))
        }
    }
    pub(super) fn intoSeekable(mut self) -> io::Result<Option<SeekInput<'a>>> {
        self.open_seekable()?;
        let stream: Option<SeekInput<'a>> = match self.seekable.take() {
            Some(Cursor::Local(s)) => Some(s),
            Some(Cursor::Owned(s)) => Some(s),
            None => None,
        };
        Ok(stream)
    }
    /// Transfer a cursor without closing it or reopening the underlying file.
    pub(super) fn intoOwnedSeekable(mut self) -> io::Result<OwnedSeekInput> {
        self.open_seekable()?;
        match self.seekable.take() {
            Some(Cursor::Owned(stream)) => Ok(stream),
            other => {
                self.seekable = other;
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Asynchronous BAM input requires ofOwnedSeekableStream",
                ))
            }
        }
    }
    pub(super) fn intoOwnedInput(mut self) -> io::Result<OwnedInput> {
        self.open_input()?;
        match self.input.take() {
            Some(Input::Owned(stream)) => Ok(stream),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Asynchronous BAM input requires ofOwnedInputStream",
            )),
        }
    }
}
impl Read for InputResource<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.open_input()?;
        if let Some(input) = &mut self.input {
            return match input {
                Input::Local(s) => s.read(bytes),
                Input::Owned(s) => s.read(bytes),
            };
        }
        let seekable = self.seekable.as_mut().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "No local input stream for htsget",
            )
        })?;
        let count = bytes.len().min(i32::MAX as usize) as i32;
        Ok(seekable.stream().readRange(bytes, 0, count)?.max(0) as usize)
    }
}
impl Drop for InputResource<'_> {
    fn drop(&mut self) {
        if let Some(stream) = self.seekable.as_mut() {
            let _ = stream.stream().close();
        }
    }
}

pub struct SamInputResource<'a> {
    data: InputResource<'a>,
    index: Option<InputResource<'a>>,
}
impl fmt::Display for SamInputResource<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "data={};index=", self.data)?;
        match &self.index {
            Some(value) => value.fmt(f),
            None => f.write_str("null"),
        }
    }
}
impl<'a> SamInputResource<'a> {
    pub fn new(data: InputResource<'a>) -> Self {
        Self { data, index: None }
    }
    pub fn of(value: &str) -> Self {
        let text = value.trim_matches(|c: char| c <= ' ');
        let url = if text
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("url:"))
        {
            &text[4..]
        } else {
            text
        };
        if known_url(url) {
            Self::ofUrl(url)
        } else {
            Self::ofFile(value)
        }
    }
    pub fn ofFile(path: impl Into<PathBuf>) -> Self {
        Self::new(InputResource::file(path))
    }
    /// Preserve the local non-regular path fallback used for named pipes.
    pub fn ofPath(path: impl Into<PathBuf>) -> Self {
        let path = IOUtil::java_file(&path.into());
        let kind = if path.is_file() {
            InputResourceType::PATH
        } else {
            InputResourceType::FILE
        };
        Self::new(InputResource::local(kind, path))
    }
    pub fn ofPathWithWrapper<C: Read + Seek + Send + 'static>(
        path: impl Into<PathBuf>,
        wrapper: impl Fn(File) -> io::Result<C> + 'a,
    ) -> Self {
        Self::new(InputResource::wrappedPath(path, wrapper))
    }
    pub fn ofUrl(value: impl Into<String>) -> Self {
        Self::new(InputResource::url(value))
    }
    pub fn ofUri(value: &str) -> io::Result<Self> {
        if value
            .split_once(':')
            .is_some_and(|(s, _)| s.eq_ignore_ascii_case("htsget"))
        {
            Ok(Self::new(InputResource::named(
                InputResourceType::HTSGET,
                value.to_owned(),
            )))
        } else if let Some(path) = file_path(value)? {
            // Check regularity on the provider path before File conversion.
            // A URI with a final escaped slash can select the File fallback.
            if path.is_file() {
                Ok(Self::new(InputResource::local(
                    InputResourceType::PATH,
                    path,
                )))
            } else {
                Ok(Self::ofFile(path))
            }
        } else if !value.contains(':') {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                r#"Cannot invoke "String.equalsIgnoreCase(String)" because the return value of "java.net.URI.getScheme()" is null"#,
            ))
        } else if known_url(value) {
            Ok(Self::ofUrl(value))
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "URI could not be interpreted as any known input resource type",
            ))
        }
    }
    pub fn ofUriWithWrapper<C: Read + Seek + Send + 'static>(
        value: &str,
        wrapper: impl Fn(File) -> io::Result<C> + 'a,
    ) -> io::Result<Self> {
        match file_path(value)? {
            Some(path) => Ok(Self::new(
                InputResource::local(InputResourceType::PATH, path).wrap(wrapper),
            )),
            None => Self::ofUri(value),
        }
    }
    pub fn ofInputStream(input: impl Read + 'a) -> Self {
        Self::new(InputResource::inputStream(input, "Read"))
    }
    pub fn ofSeekableStream(stream: impl SeekableStream + 'a) -> Self {
        let label = stream.getSource().unwrap_or("SeekableStream").to_owned();
        Self::new(InputResource::seekableStream(stream, label))
    }
    pub fn ofOwnedInputStream(input: impl Read + Send + 'static) -> Self {
        Self::new(InputResource::ownedInputStream(input, "Read"))
    }
    pub fn ofOwnedSeekableStream(stream: impl SeekableStream + Send + 'static) -> Self {
        let label = stream.getSource().unwrap_or("SeekableStream").to_owned();
        Self::new(InputResource::ownedSeekableStream(stream, label))
    }
    pub fn data(&self) -> &InputResource<'a> {
        &self.data
    }
    pub fn dataMut(&mut self) -> &mut InputResource<'a> {
        &mut self.data
    }
    pub fn indexMaybe(&self) -> Option<&InputResource<'a>> {
        self.index.as_ref()
    }
    pub fn indexMaybeMut(&mut self) -> Option<&mut InputResource<'a>> {
        self.index.as_mut()
    }
    /// Replacing an index preserves the data stream's current position.
    pub fn index(&mut self, index: InputResource<'a>) -> &mut Self {
        self.index = Some(index);
        self
    }
    pub fn indexFile(&mut self, path: impl Into<PathBuf>) -> &mut Self {
        self.index(InputResource::file(path))
    }
    pub fn indexPath(&mut self, path: impl Into<PathBuf>) -> &mut Self {
        self.index(InputResource::path(path))
    }
    pub fn indexPathWithWrapper<C: Read + Seek + Send + 'static>(
        &mut self,
        path: impl Into<PathBuf>,
        wrapper: impl Fn(File) -> io::Result<C> + 'a,
    ) -> &mut Self {
        self.index(InputResource::wrappedPath(path, wrapper))
    }
    pub fn indexUrl(&mut self, value: impl Into<String>) -> &mut Self {
        self.index(InputResource::url(value))
    }
    pub fn indexInputStream(&mut self, input: impl Read + 'a) -> &mut Self {
        self.index(InputResource::inputStream(input, "Read"))
    }
    pub fn indexSeekableStream(&mut self, stream: impl SeekableStream + 'a) -> &mut Self {
        let label = stream.getSource().unwrap_or("SeekableStream").to_owned();
        self.index(InputResource::seekableStream(stream, label))
    }
    pub(super) fn intoParts(self) -> (InputResource<'a>, Option<InputResource<'a>>) {
        (self.data, self.index)
    }
}
