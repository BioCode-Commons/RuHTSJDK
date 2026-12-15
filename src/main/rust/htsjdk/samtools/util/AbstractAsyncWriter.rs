//! Single-producer writer with one dedicated consumer thread and bounded
//! backpressure. Call close to join the worker and observe outstanding errors.
#![allow(non_snake_case)]

use super::RuntimeIOException;
use std::{
    io,
    sync::{
        atomic::{AtomicI32, Ordering},
        mpsc::{sync_channel, SyncSender},
    },
    thread::{self, JoinHandle},
};

static THREADS_CREATED: AtomicI32 = AtomicI32::new(0);

/// Implement these hooks in place of subclassing Java's AbstractAsyncWriter.
/// Records move to the worker. Finalization runs on the caller after a drain.
pub trait AsyncWriterSink<T>: Send + 'static {
    fn getThreadNamePrefix(&self) -> &str;
    fn synchronouslyWrite(&mut self, item: T) -> io::Result<()>;
    fn synchronouslyClose(&mut self) -> io::Result<()>;
}

type Worker<T> = JoinHandle<io::Result<Box<dyn AsyncWriterSink<T>>>>;

pub struct AbstractAsyncWriter<T: Send + 'static> {
    sender: Option<SyncSender<T>>,
    worker: Option<Worker<T>>,
}

impl<T: Send + 'static> AbstractAsyncWriter<T> {
    pub const DEFAULT_QUEUE_SIZE: i32 = 2000;

    pub fn new(sink: impl AsyncWriterSink<T>, queue_size: i32) -> io::Result<Self> {
        if queue_size <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "IllegalArgumentException",
            ));
        }
        let id = THREADS_CREATED.fetch_add(1, Ordering::Relaxed);
        let name = format!("{}{id}", sink.getThreadNamePrefix());
        if name.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Thread name contains a null byte",
            ));
        }
        let (sender, receiver) = sync_channel(queue_size as usize);
        let mut sink: Box<dyn AsyncWriterSink<T>> = Box::new(sink);
        let worker = thread::Builder::new().name(name).spawn(move || {
            // Dropping the receiver on error also wakes a producer blocked
            // on a full queue. The original failure travels through join.
            for item in receiver {
                sink.synchronouslyWrite(item)?;
            }
            Ok(sink)
        })?;
        Ok(Self {
            sender: Some(sender),
            worker: Some(worker),
        })
    }

    fn stopped(&self) -> bool {
        self.worker.as_ref().is_some_and(JoinHandle::is_finished)
    }

    /// Block when the queue is full and report an observed worker failure
    /// before or after enqueueing, whichever occurs first.
    pub fn write(&mut self, item: T) -> io::Result<()> {
        if self.stopped() {
            self.close()?;
        }
        let sender = self.sender.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                RuntimeIOException::withMessage("Attempt to add record to closed writer."),
            )
        })?;
        if sender.send(item).is_err() || self.stopped() {
            return self.close();
        }
        Ok(())
    }

    /// Disconnect the producer, drain queued items in order, then run the
    /// close hook exactly once. Further close calls are harmless.
    pub fn close(&mut self) -> io::Result<()> {
        self.sender = None;
        if let Some(worker) = self.worker.take() {
            let mut sink = worker.join().map_err(|panic| {
                let message = panic
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("Writer thread panicked");
                io::Error::other(message.to_owned())
            })??;
            sink.synchronouslyClose()?;
        }
        Ok(())
    }
}

impl<T: Send + 'static> Drop for AbstractAsyncWriter<T> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
