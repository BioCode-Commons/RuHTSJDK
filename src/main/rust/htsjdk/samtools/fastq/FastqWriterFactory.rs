//! Select synchronous or asynchronous FASTQ output and optional MD5 creation.
//! Both settings default to false, matching HTSJDK without system overrides.
#![allow(non_snake_case)]

use super::{AsyncFastqWriter, BasicFastqWriter, FastqRecord, FastqWriter};
use std::{io, path::Path};

#[derive(Debug, Default, Clone)]
pub struct FastqWriterFactory {
    use_async_io: bool,
    create_md5: bool,
}

impl FastqWriterFactory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn setUseAsyncIo(&mut self, enabled: bool) {
        self.use_async_io = enabled;
    }
    pub fn setCreateMd5(&mut self, enabled: bool) {
        self.create_md5 = enabled;
    }

    pub fn newWriter(&self, output: impl AsRef<Path>) -> io::Result<Box<dyn FastqWriter + Send>> {
        let writer = BasicFastqWriter::createWithMd5(output, self.create_md5)?;
        if self.use_async_io {
            Ok(Box::new(AsyncFastqWriter::new(
                writer,
                AsyncFastqWriter::DEFAULT_QUEUE_SIZE,
            )?))
        } else {
            Ok(Box::new(writer))
        }
    }
}

impl<W: FastqWriter + ?Sized> FastqWriter for Box<W> {
    fn write(&mut self, record: &FastqRecord) -> io::Result<()> {
        (**self).write(record)
    }
    fn close(&mut self) -> io::Result<()> {
        (**self).close()
    }
}
