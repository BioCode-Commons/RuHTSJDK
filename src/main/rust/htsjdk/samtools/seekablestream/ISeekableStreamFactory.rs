//! HTSJDK 5.0.0 seekable resource factory and native channel wrapper.
#![allow(non_snake_case)]
use super::{SeekableBufferedStream, SeekableFactoryError, SeekableStream};
use std::{
    fs::File,
    io::{self, Read, Seek},
};

trait Channel: Read + Seek + Send {}
impl<T: Read + Seek + Send> Channel for T {}
type FileWrapper<'a> = dyn FnOnce(File) -> io::Result<Box<dyn Channel>> + 'a;
type Stream = Box<dyn SeekableStream + Send>;
type StreamWrapper<'a> = dyn FnOnce(Stream) -> io::Result<Stream> + 'a;
enum Wrapper<'a> {
    File(Box<FileWrapper<'a>>),
    Stream(Box<StreamWrapper<'a>>),
}

/// A single-use transformation of a newly opened seekable channel.
/// Ordinary local files and legacy URL transports bypass both callback types.
pub struct SeekableWrapper<'a>(Wrapper<'a>);
impl<'a> SeekableWrapper<'a> {
    /// Transform a native file handle on a filesystem backed by local files.
    pub fn new<C: Read + Seek + Send + 'static>(
        wrap: impl FnOnce(File) -> io::Result<C> + 'a,
    ) -> Self {
        Self(Wrapper::File(Box::new(move |file| {
            Ok(Box::new(wrap(file)?))
        })))
    }

    /// Wrap an opened provider channel without converting its URI to a file.
    /// The callback can return the original stream or a seekable adapter.
    pub fn forStream<S: SeekableStream + Send + 'static>(
        wrap: impl FnOnce(Box<dyn SeekableStream + Send>) -> io::Result<S> + 'a,
    ) -> Self {
        Self(Wrapper::Stream(Box::new(move |stream| {
            Ok(Box::new(wrap(stream)?))
        })))
    }

    pub fn apply(self, file: File) -> io::Result<impl Read + Seek + Send + 'static> {
        match self.0 {
            Wrapper::File(wrap) => wrap(file),
            Wrapper::Stream(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "A provider wrapper requires a seekable stream",
            )),
        }
    }
    pub fn applyToStream(self, stream: Stream) -> io::Result<Stream> {
        match self.0 {
            Wrapper::Stream(wrap) => wrap(stream),
            Wrapper::File(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "A file wrapper requires a local file",
            )),
        }
    }
    pub(super) fn wraps_stream(&self) -> bool {
        matches!(self.0, Wrapper::Stream(_))
    }
}
type Result<T> = std::result::Result<T, SeekableFactoryError>;
pub trait ISeekableStreamFactory: Send + Sync {
    fn getStreamFor(&self, path: &str) -> Result<Box<dyn SeekableStream>>;
    fn getStreamForURL(&self, external_form: &str) -> Result<Box<dyn SeekableStream>> {
        self.getStreamFor(external_form)
    }
    /// Return a stream that can move to a background reader. A custom factory
    /// can return None to keep its existing getStreamForURL implementation.
    fn getOwnedStreamForURL(
        &self,
        _external_form: &str,
    ) -> Result<Option<Box<dyn SeekableStream + Send>>> {
        Ok(None)
    }
    fn getStreamForWithWrapper(
        &self,
        path: &str,
        wrapper: Option<SeekableWrapper<'_>>,
    ) -> Result<Box<dyn SeekableStream>> {
        if wrapper.is_some() {
            return Err(SeekableFactoryError::unsupported(
                "This factory doesn't support adding wrappers",
            ));
        }
        self.getStreamFor(path)
    }
    fn getBufferedStream<'a>(
        &self,
        stream: Box<dyn SeekableStream + 'a>,
    ) -> Result<Box<dyn SeekableStream + 'a>> {
        self.getBufferedStreamWithSize(
            stream,
            SeekableBufferedStream::<Box<dyn SeekableStream>>::DEFAULT_BUFFER_SIZE,
        )
    }
    fn getBufferedStreamWithSize<'a>(
        &self,
        stream: Box<dyn SeekableStream + 'a>,
        size: i32,
    ) -> Result<Box<dyn SeekableStream + 'a>> {
        if size == 0 {
            return Ok(stream);
        }
        if size < 0 {
            return Err(SeekableFactoryError::argument("Buffer size <= 0"));
        }
        let buffered = SeekableBufferedStream::withBufferSize(stream, size)
            .map_err(SeekableFactoryError::io)?;
        Ok(Box::new(buffered))
    }
}
