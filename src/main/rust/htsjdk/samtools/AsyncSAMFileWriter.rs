//! A bounded asynchronous SAM writer. The single worker owns its sink, so
//! a factory may initialize a non-Send BAM compressor on the worker itself.
//! Explicit close drains the queue and returns any outstanding worker error.
#![allow(non_snake_case)]

use super::{
    util::{AbstractAsyncWriter, ProgressLoggerInterface, RuntimeIOException, SortingError},
    SAMFileHeader, SAMFileWriter, SAMRecord, SAMWriterError,
};
use std::{
    io,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, SyncSender},
        Arc, OnceLock,
    },
    thread::{self, JoinHandle},
};

type Result<T> = std::result::Result<T, SAMWriterError>;
static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

enum Command {
    Add(Box<SAMRecord>),
    Check(bool, SyncSender<Result<()>>),
    Progress(Option<Box<dyn ProgressLoggerInterface + Send>>),
}

#[derive(Default)]
struct Drain {
    closing: AtomicBool,
    pending_write: OnceLock<SAMWriterError>,
}

impl Drain {
    // A failure already visible at close skips the hook. A failure during
    // the drain must still finalize the sink. The sink can be non-Send,
    // so the worker that owns it runs its close hook.
    fn write_failure(
        &self,
        out: &mut impl SAMFileWriter,
        error: SAMWriterError,
        cancelled: impl FnOnce() -> bool,
    ) -> SAMWriterError {
        // On abandonment, Drop sets cancellation before closing. Observe
        // that flag only after acquiring the close request.
        if self.closing.load(Ordering::Acquire) && !cancelled() {
            if let Err(close_error) = out.close() {
                // Java reports the close error first and leaves the write
                // error pending for the next close.
                let _ = self.pending_write.set(error);
                return close_error;
            }
        }
        error
    }
}

pub struct AsyncSAMFileWriter {
    drain: Arc<Drain>,
    sender: Option<SyncSender<Command>>,
    worker: Option<JoinHandle<Result<()>>>,
    header: Option<SAMFileHeader>,
    cancel_on_drop: Option<Arc<AtomicBool>>,
}
fn closed() -> SAMWriterError {
    SAMWriterError::Sorting(SortingError::RuntimeIOException(io::Error::new(
        io::ErrorKind::BrokenPipe,
        RuntimeIOException::withMessage("Attempt to add record to closed writer."),
    )))
}

impl AsyncSAMFileWriter {
    pub const DEFAULT_QUEUE_SIZE: i32 = AbstractAsyncWriter::<SAMRecord>::DEFAULT_QUEUE_SIZE;
    pub fn new(out: impl SAMFileWriter + Send + 'static) -> Result<Self> {
        Self::withQueueSize(out, Self::DEFAULT_QUEUE_SIZE)
    }
    pub fn withQueueSize(out: impl SAMFileWriter + Send + 'static, queueSize: i32) -> Result<Self> {
        Self::withFactory(move || Ok(out), queueSize)
    }
    /// Construct the underlying writer and set its header in the supplied
    /// factory. The header returned by getFileHeader is a logical snapshot.
    pub fn withFactory<W, F>(factory: F, queueSize: i32) -> Result<Self>
    where
        W: SAMFileWriter + 'static,
        F: FnOnce() -> Result<W> + Send + 'static,
    {
        Self::withFactoryPolicy(factory, queueSize, false)
    }
    // Factory-owned SAM and BAM files need to distinguish caller abandonment
    // from explicit close. Stream writers keep the usual drain-on-drop policy.
    pub(super) fn withFactoryPolicy<W, F>(factory: F, queueSize: i32, abandon: bool) -> Result<Self>
    where
        W: SAMFileWriter + 'static,
        F: FnOnce() -> Result<W> + Send + 'static,
    {
        if queueSize <= 0 {
            // The factory constructs the synchronous writer, including
            // header output, before the async wrapper allocates its queue.
            // A header failure therefore takes precedence over capacity.
            drop(factory()?);
            return Err(SAMWriterError::InvalidAsyncQueueSize);
        }
        let (sender, receiver) = mpsc::sync_channel(queueSize as usize);
        let (ready, init) = mpsc::sync_channel(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let cancel_on_drop = abandon.then(|| Arc::new(AtomicBool::new(false)));
        let flag = cancel_on_drop.clone();
        let drain = Arc::new(Drain::default());
        let worker_drain = Arc::clone(&drain);
        // BAM factories run on the worker. Forward only the function pointer;
        // each thread remains responsible for its own encoder state.
        #[cfg(feature = "scoped-bgzf")]
        let factory = {
            use super::util::BlockCompressedOutputStream;
            let encoder = BlockCompressedOutputStream::scopedBgzfEncoder();
            move || match encoder {
                Some(f) => BlockCompressedOutputStream::withScopedBgzfEncoder(f, factory),
                None => factory(),
            }
        };
        let worker = thread::Builder::new()
            .name(format!("SAMFileWriterThread-{id}"))
            .spawn(move || -> Result<()> {
                let cancelled = || {
                    flag.as_ref()
                        .is_some_and(|value| value.load(Ordering::Acquire))
                };
                let mut out = factory()?;
                let header = out
                    .getFileHeader()
                    .map(SAMFileHeader::tryClone)
                    .transpose()?;
                if ready.send(header).is_err() {
                    return if abandon { Ok(()) } else { out.close() };
                }
                for command in receiver {
                    if cancelled() {
                        return Ok(());
                    }
                    match command {
                        Command::Add(record) => {
                            if let Err(write_error) = out.addAlignment(*record) {
                                return Err(worker_drain.write_failure(
                                    &mut out,
                                    write_error,
                                    cancelled,
                                ));
                            }
                        }
                        Command::Check(value, reply) => {
                            let _ = reply.send(out.setSortOrderChecking(value));
                        }
                        Command::Progress(progress) => out.setProgressLogger(progress),
                    }
                }
                if cancelled() {
                    Ok(())
                } else {
                    out.close()
                }
            })?;
        let header = match init.recv() {
            Ok(header) => header,
            Err(_) => {
                Self::join(worker)?;
                return Err(closed());
            }
        };
        Ok(Self {
            drain,
            sender: Some(sender),
            worker: Some(worker),
            cancel_on_drop,
            header,
        })
    }
    fn join(worker: JoinHandle<Result<()>>) -> Result<()> {
        worker.join().map_err(|panic| {
            let text = panic
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("Writer thread panicked");
            io::Error::other(text.to_owned())
        })?
    }
    pub fn getThreadNamePrefix(&self) -> &'static str {
        "SAMFileWriterThread-"
    }
    pub fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        self.header.as_ref()
    }
    pub fn addAlignment(&mut self, record: SAMRecord) -> Result<()> {
        let sent = self
            .sender
            .as_ref()
            .ok_or_else(closed)?
            .send(Command::Add(Box::new(record)));
        if sent.is_err() || self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            self.close()?;
            if sent.is_err() {
                return Err(closed());
            }
        }
        Ok(())
    }
    pub fn write(&mut self, record: SAMRecord) -> Result<()> {
        self.addAlignment(record)
    }
    /// Configuration is queued with records. If the worker has failed, its
    /// error remains pending for the next fallible operation.
    pub fn setProgressLogger(&mut self, progress: Option<Box<dyn ProgressLoggerInterface + Send>>) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(Command::Progress(progress));
        }
    }
    pub fn setSortOrderChecking(&mut self, check: bool) -> Result<()> {
        let (reply, received) = mpsc::sync_channel(0);
        let sender = self.sender.as_ref().ok_or_else(closed)?;
        if sender.send(Command::Check(check, reply)).is_ok() {
            if let Ok(answer) = received.recv() {
                return answer;
            }
        }
        self.close()?;
        Err(closed())
    }
    pub fn close(&mut self) -> Result<()> {
        self.drain.closing.store(true, Ordering::Release);
        self.sender = None;
        if let Some(worker) = self.worker.take() {
            Self::join(worker)?;
        }
        // The worker held the only other reference and has joined. A late
        // add on this closed writer must not consume the pending failure.
        if let Some(error) = Arc::get_mut(&mut self.drain).and_then(|d| d.pending_write.take()) {
            return Err(error);
        }
        Ok(())
    }
}
impl Drop for AsyncSAMFileWriter {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel_on_drop {
            // Signal before disconnecting, even when there is no free slot
            // to enqueue a command. Joining also waits for in-flight writes.
            flag.store(true, Ordering::Release);
        }
        let _ = self.close();
    }
}
impl SAMFileWriter for AsyncSAMFileWriter {
    fn addAlignment(&mut self, alignment: SAMRecord) -> Result<()> {
        Self::addAlignment(self, alignment)
    }
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        Self::getFileHeader(self)
    }
    fn setProgressLogger(&mut self, progress: Option<Box<dyn ProgressLoggerInterface + Send>>) {
        Self::setProgressLogger(self, progress);
    }
    fn setSortOrderChecking(&mut self, check: bool) -> Result<()> {
        Self::setSortOrderChecking(self, check)
    }
    fn close(&mut self) -> Result<()> {
        Self::close(self)
    }
}
