//! FIFO FASTQ writer using a dedicated thread and a bounded queue.
#![allow(non_snake_case)]

use super::{FastqRecord, FastqWriter};
use crate::htsjdk::samtools::util::{AbstractAsyncWriter, AsyncWriterSink};
use std::io;

struct Sink<W>(W);

impl<W: FastqWriter + Send + 'static> AsyncWriterSink<FastqRecord> for Sink<W> {
    fn getThreadNamePrefix(&self) -> &str {
        "FastqWriterThread-"
    }
    fn synchronouslyWrite(&mut self, item: FastqRecord) -> io::Result<()> {
        self.0.write(&item)
    }
    fn synchronouslyClose(&mut self) -> io::Result<()> {
        self.0.close()
    }
}

pub struct AsyncFastqWriter {
    inner: AbstractAsyncWriter<FastqRecord>,
}

impl AsyncFastqWriter {
    pub const DEFAULT_QUEUE_SIZE: i32 = AbstractAsyncWriter::<FastqRecord>::DEFAULT_QUEUE_SIZE;

    pub fn new(writer: impl FastqWriter + Send + 'static, queue_size: i32) -> io::Result<Self> {
        Ok(Self {
            inner: AbstractAsyncWriter::new(Sink(writer), queue_size)?,
        })
    }

    /// Transfer a record into the queue without copying its strings.
    pub fn writeOwned(&mut self, record: FastqRecord) -> io::Result<()> {
        self.inner.write(record)
    }

    pub fn write(&mut self, record: &FastqRecord) -> io::Result<()> {
        self.writeOwned(record.clone())
    }

    pub fn close(&mut self) -> io::Result<()> {
        self.inner.close()
    }
}

impl FastqWriter for AsyncFastqWriter {
    fn write(&mut self, record: &FastqRecord) -> io::Result<()> {
        Self::write(self, record)
    }
    fn close(&mut self) -> io::Result<()> {
        Self::close(self)
    }
}
