//! Bounded FIFO writer. Header calls run on the submitting thread. Variant
//! writes run on the worker. Close drains the queue before closing the sink.
#![allow(non_snake_case)]
use super::{super::VariantContext, VariantContextWriter};
use crate::htsjdk::{
    samtools::util::{AbstractAsyncWriter, AsyncWriterSink},
    variant::vcf::VCFHeader,
};
use std::{
    io,
    sync::{Arc, Mutex},
};

struct Sink<W>(Arc<Mutex<W>>);
impl<W: VariantContextWriter + Send + 'static> AsyncWriterSink<VariantContext> for Sink<W> {
    fn getThreadNamePrefix(&self) -> &str {
        "VariantContextWriterThread-"
    }
    fn synchronouslyWrite(&mut self, item: VariantContext) -> io::Result<()> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).add(item)
    }
    fn synchronouslyClose(&mut self) -> io::Result<()> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).close()
    }
}
pub struct AsyncVariantContextWriter<W> {
    queue: AbstractAsyncWriter<VariantContext>,
    inner: Arc<Mutex<W>>,
}
impl<W: VariantContextWriter + Send + 'static> AsyncVariantContextWriter<W> {
    pub const DEFAULT_QUEUE_SIZE: i32 = AbstractAsyncWriter::<VariantContext>::DEFAULT_QUEUE_SIZE;
    pub fn new(out: W) -> io::Result<Self> {
        Self::withQueueSize(out, Self::DEFAULT_QUEUE_SIZE)
    }
    pub fn withQueueSize(out: W, queueSize: i32) -> io::Result<Self> {
        let inner = Arc::new(Mutex::new(out));
        let queue = AbstractAsyncWriter::new(Sink(inner.clone()), queueSize)?;
        Ok(Self { queue, inner })
    }
    pub fn write(&mut self, item: VariantContext) -> io::Result<()> {
        self.queue.write(item)
    }
}
impl<W: VariantContextWriter + Send + 'static> VariantContextWriter
    for AsyncVariantContextWriter<W>
{
    fn writeHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .writeHeader(header)
    }
    fn setHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .setHeader(header)
    }
    fn add(&mut self, vc: VariantContext) -> io::Result<()> {
        self.write(vc)
    }
    fn checkError(&self) -> bool {
        false
    }
    fn close(&mut self) -> io::Result<()> {
        self.queue.close()
    }
}
