//! Single-producer writer with one dedicated consumer thread and bounded
//! backpressure. Call close to join the worker and observe outstanding errors.
#![allow(non_snake_case)]

use super::RuntimeIOException;
use std::{
    io,
    sync::{
        atomic::{AtomicI32, Ordering},
        mpsc::{sync_channel, SyncSender},
        Arc, OnceLock,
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

type Worker<T> = JoinHandle<Box<dyn AsyncWriterSink<T>>>;

pub struct AbstractAsyncWriter<T: Send + 'static> {
    sender: Option<SyncSender<T>>,
    worker: Option<Worker<T>>,
    failure: Arc<OnceLock<io::Error>>,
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
        let failure = Arc::new(OnceLock::new());
        let worker_failure = Arc::clone(&failure);
        let worker = thread::Builder::new().name(name).spawn(move || {
            for item in receiver {
                if let Err(error) = sink.synchronouslyWrite(item) {
                    // Publish before dropping the receiver wakes a blocked producer.
                    worker_failure
                        .set(error)
                        .expect("only the first failure stops the worker");
                    break;
                }
            }
            sink
        })?;
        Ok(Self {
            sender: Some(sender),
            worker: Some(worker),
            failure,
        })
    }

    fn stopped(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| self.failure.get().is_some() || worker.is_finished())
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

    /// A write error observed before close suppresses the close hook. An
    /// error raised during the drain is reported after the hook instead.
    pub fn close(&mut self) -> io::Result<()> {
        if let Some(worker) = self.worker.take() {
            let failed_before_close = self.failure.get().is_some();
            self.sender = None;
            let mut sink = worker.join().map_err(|panic| {
                let message = panic
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("Writer thread panicked");
                io::Error::other(message.to_owned())
            })?;
            if !failed_before_close {
                // If this fails, Java leaves the worker error for the next
                // close. A write on the closed writer must not consume it.
                sink.synchronouslyClose()?;
            }
        }
        // The worker was the only other owner and has now joined.
        match Arc::get_mut(&mut self.failure).and_then(OnceLock::take) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl<T: Send + 'static> Drop for AbstractAsyncWriter<T> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct FailingSink(Arc<AtomicUsize>);

    impl AsyncWriterSink<()> for FailingSink {
        fn getThreadNamePrefix(&self) -> &str {
            "FailingSink"
        }

        fn synchronouslyWrite(&mut self, _: ()) -> io::Result<()> {
            Err(io::Error::other("write"))
        }

        fn synchronouslyClose(&mut self) -> io::Result<()> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Err(io::Error::other("close"))
        }
    }

    #[test]
    fn close_reports_a_short_stream_write_once() {
        use std::io::Write;
        struct ShortStream(io::Cursor<[u8; 2]>);
        impl AsyncWriterSink<Vec<u8>> for ShortStream {
            fn getThreadNamePrefix(&self) -> &str {
                "ShortStream"
            }
            fn synchronouslyWrite(&mut self, bytes: Vec<u8>) -> io::Result<()> {
                self.0.write_all(&bytes)
            }
            fn synchronouslyClose(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        let mut writer = AbstractAsyncWriter::new(ShortStream(io::Cursor::new([0; 2])), 1).unwrap();
        // Queue directly so that only close can observe the failure.
        writer.sender.as_ref().unwrap().send(vec![1, 2, 3]).unwrap();
        assert_eq!(writer.close().unwrap_err().kind(), io::ErrorKind::WriteZero);
        assert_eq!(
            writer.write(vec![]).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        writer.close().unwrap();
    }

    #[test]
    fn failure_before_close_skips_the_hook() {
        let closes = Arc::new(AtomicUsize::new(0));
        let mut writer = AbstractAsyncWriter::new(FailingSink(closes.clone()), 1).unwrap();
        let result = writer.write(());
        let failure = match result {
            Err(error) => error,
            Ok(()) => {
                while !writer.stopped() {
                    thread::yield_now();
                }
                writer.close().unwrap_err()
            }
        };
        assert_eq!(failure.to_string(), "write");
        writer.close().unwrap();
        assert_eq!(closes.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn close_failure_takes_precedence_over_an_in_flight_write() {
        let closes = Arc::new(AtomicUsize::new(0));
        let mut sink = FailingSink(closes.clone());
        let (sender, receiver) = sync_channel::<()>(1);
        let failure = Arc::new(OnceLock::new());
        let slot = failure.clone();
        // Synchronize with the sender's disconnection instead of sleeping.
        let worker = thread::spawn(move || {
            assert!(receiver.recv().is_err());
            slot.set(sink.synchronouslyWrite(()).unwrap_err()).unwrap();
            Box::new(sink) as Box<dyn AsyncWriterSink<()>>
        });
        let mut writer = AbstractAsyncWriter {
            sender: Some(sender),
            worker: Some(worker),
            failure,
        };
        assert_eq!(writer.close().unwrap_err().to_string(), "close");
        assert_eq!(
            writer.write(()).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(writer.close().unwrap_err().to_string(), "write");
        writer.close().unwrap();
        assert_eq!(closes.load(Ordering::Relaxed), 1);
    }
}
