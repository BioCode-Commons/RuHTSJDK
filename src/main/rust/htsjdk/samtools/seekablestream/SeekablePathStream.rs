//! HTSJDK 5.0.0 seekable local or provider path, optionally wrapped by a native channel.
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
    fn position(&mut self) -> io::Result<i64> {
        match self {
            Self::File(f) => Ok(f.stream_position()? as i64),
            Self::Wrapped(c) => Ok(c.stream_position()? as i64),
        }
    }
    fn seek(&mut self, pos: i64) -> io::Result<()> {
        match self {
            Self::File(f) => f.seek(SeekFrom::Start(seek_target(0, pos)?)).map(|_| ()),
            Self::Wrapped(c) => c.seek(SeekFrom::Start(seek_target(0, pos)?)).map(|_| ()),
        }
    }
    fn read_into(&mut self, buffer: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        match self {
            Self::File(f) => read_file(f, range(Some(buffer), offset, length)?, true),
            Self::Wrapped(c) => read_file(c, range(Some(buffer), offset, length)?, true),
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
    pub(crate) fn withWrapper<C: Read + Seek + Send + 'static>(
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
        self.input.with(Input::position)
    }
    fn eof(&self) -> io::Result<bool> {
        Ok(self.length()? == self.position()?)
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.input.with(|input| input.seek(position))
    }
    fn skip(&mut self, count: i64) -> io::Result<i64> {
        self.input.with(|input| {
            let start = input.position()?;
            input.seek(start.wrapping_add(count))?;
            Ok(input.position()?.wrapping_sub(start))
        })
    }
    fn read(&mut self) -> io::Result<i32> {
        let mut byte = [0];
        // The one-byte overload makes a single channel call, even on zero.
        let count = self.input.with(|input| input.read_into(&mut byte, 0, 1))?;
        Ok(if count == 1 {
            i32::from(byte[0])
        } else {
            count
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
        let buffer = buffer.ok_or_else(|| invalid("NullPointerException"))?;
        if offset.checked_add(length).is_none() {
            return Err(invalid("IndexOutOfBoundsException"));
        }
        range(Some(buffer), offset, length)?;
        if length == 0 {
            return Ok(0);
        }
        self.input
            .with(|input| input.read_into(buffer, offset, length))
    }
    fn close(&mut self) -> io::Result<()> {
        self.input.close();
        Ok(())
    }
}
impl_seekable_io!(SeekablePathStream,);
