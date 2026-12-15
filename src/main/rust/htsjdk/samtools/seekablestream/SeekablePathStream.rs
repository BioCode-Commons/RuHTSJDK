//! HTSJDK 5.0.0 seekable local path, optionally wrapped by a native channel.
#![allow(non_snake_case)]
use super::seekable_stream::{
    impl_seekable_io, invalid, range, read_file, seek_target, Handle, Registry,
};
use super::SeekableStream;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

trait Channel: Read + Seek + Send {}
impl<T: Read + Seek + Send> Channel for T {}

enum Input {
    File(File),
    Wrapped(Box<dyn Channel>),
}
impl Input {
    fn channel(&mut self) -> &mut dyn Channel {
        match self {
            Self::File(f) => f,
            Self::Wrapped(c) => c.as_mut(),
        }
    }
    fn size(&mut self) -> io::Result<i64> {
        match self {
            Self::File(f) => Ok(f.metadata()?.len() as i64),
            Self::Wrapped(c) => {
                let saved = c.stream_position()?;
                let size = c.seek(SeekFrom::End(0))?;
                c.seek(SeekFrom::Start(saved))?;
                Ok(size as i64)
            }
        }
    }
}

static PATHS: Registry<Input> = Registry::new();

pub struct SeekablePathStream {
    source: String,
    input: Handle<Input>,
    mark: Option<i64>,
}

impl SeekablePathStream {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        Self::open(path, Input::File(File::open(path)?))
    }
    /// The no-wrapper constructor corresponds to a null Java wrapper.
    /// A wrapper must support seeking to the end and back to measure its size.
    pub fn withWrapper<C: Read + Seek + Send + 'static>(
        path: impl AsRef<Path>,
        wrapper: impl FnOnce(File) -> io::Result<C>,
    ) -> io::Result<Self> {
        let path = path.as_ref();
        let reader = wrapper(File::open(path)?)?;
        Self::open(path, Input::Wrapped(Box::new(reader)))
    }
    fn open(path: &Path, input: Input) -> io::Result<Self> {
        let source = std::env::current_dir()?
            .join(path)
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            source,
            input: PATHS.open(input),
            mark: None,
        })
    }
    pub fn closeAllInstances() {
        PATHS.close_all();
    }
}
impl SeekableStream for SeekablePathStream {
    fn getSource(&self) -> Option<&str> {
        Some(&self.source)
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn length(&self) -> io::Result<i64> {
        Ok(self.input.with(Input::size).unwrap_or(0))
    }
    fn position(&self) -> io::Result<i64> {
        self.input
            .with(|input| Ok(input.channel().stream_position()? as i64))
    }
    fn eof(&self) -> io::Result<bool> {
        Ok(self.length()? == self.position()?)
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.input.with(|input| {
            input
                .channel()
                .seek(SeekFrom::Start(seek_target(0, position)?))
                .map(|_| ())
        })
    }
    fn skip(&mut self, count: i64) -> io::Result<i64> {
        self.input.with(|input| {
            let channel = input.channel();
            let start = channel.stream_position()? as i64;
            let end = channel.seek(SeekFrom::Start(seek_target(start, count)?))?;
            Ok((end as i64).wrapping_sub(start))
        })
    }
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        length: i32,
    ) -> io::Result<i32> {
        if length < 0 {
            return Err(invalid("IndexOutOfBoundsException"));
        }
        let output = range(buffer, offset, length)?;
        if length == 0 {
            return Ok(0);
        }
        self.input
            .with(|input| read_file(input.channel(), output, true))
    }
    fn close(&mut self) -> io::Result<()> {
        self.input.close();
        Ok(())
    }
}
impl_seekable_io!(SeekablePathStream,);
