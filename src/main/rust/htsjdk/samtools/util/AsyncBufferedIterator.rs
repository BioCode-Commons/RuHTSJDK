/*
 * The MIT License
 *
 * Copyright (c) 2016 Daniel Cameron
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

//! Bounded, batched read-ahead with a dedicated worker thread. The caller sees
//! ordered records followed by any failure encountered while filling the batch.
#![allow(non_snake_case)]

use super::{CloseableIterator, IteratorError};
use std::{
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        mpsc::{sync_channel, Receiver},
        Arc,
    },
    thread::{self, JoinHandle},
    vec::IntoIter,
};

static THREADS_CREATED: AtomicI32 = AtomicI32::new(0);

type Cleanup = Box<dyn FnOnce() + Send>;

struct Batch<T> {
    values: IntoIter<T>,
    failure: Option<(io::ErrorKind, String)>,
    terminal: bool,
}

impl<T> Batch<T> {
    fn empty() -> Self {
        Self {
            values: Vec::new().into_iter(),
            failure: None,
            terminal: false,
        }
    }

    fn error(&self) -> Option<io::Error> {
        self.failure
            .as_ref()
            .map(|(kind, msg)| io::Error::new(*kind, msg.clone()))
    }
}

pub struct AsyncBufferedIterator<T> {
    blocks: Option<Receiver<Batch<T>>>,
    worker: Option<JoinHandle<Cleanup>>,
    stop: Arc<AtomicBool>,
    current: Batch<T>,
    failed: bool,
}

impl<T: Send + 'static> AsyncBufferedIterator<T> {
    pub fn new(
        source: impl Iterator<Item = T> + Send + 'static,
        buffer_size: i32,
    ) -> io::Result<Self> {
        Self::withBufferCount(source, buffer_size, 1)
    }

    pub fn withBufferCount(
        source: impl Iterator<Item = T> + Send + 'static,
        buffer_size: i32,
        buffer_count: i32,
    ) -> io::Result<Self> {
        Self::withThreadName(source, buffer_size, buffer_count, None)
    }

    pub fn withThreadName(
        source: impl Iterator<Item = T> + Send + 'static,
        buffer_size: i32,
        buffer_count: i32,
        thread_name: Option<&str>,
    ) -> io::Result<Self> {
        Self::spawn(
            source,
            buffer_size,
            buffer_count,
            thread_name,
            None,
            |i| Ok(i.next()),
            |_| {},
        )
    }

    /// Use a fallible source, such as a FASTQ reader. Report a failure only
    /// after the preceding successful records have been consumed.
    pub fn fromFallible(
        source: impl Iterator<Item = io::Result<T>> + Send + 'static,
        buffer_size: i32,
        buffer_count: i32,
        thread_name: Option<&str>,
    ) -> io::Result<Self> {
        Self::spawn(
            source,
            buffer_size,
            buffer_count,
            thread_name,
            None,
            |i| i.next().transpose(),
            |_| {},
        )
    }

    /// Invoke the underlying close hook on the foreground thread, after join.
    pub fn fromCloseable(
        source: impl CloseableIterator<Item = T> + Send + 'static,
        buffer_size: i32,
        buffer_count: i32,
        thread_name: Option<&str>,
    ) -> io::Result<Self> {
        Self::spawn(
            source,
            buffer_size,
            buffer_count,
            thread_name,
            Some(CloseableIterator::hasNext),
            |i| Ok(i.next()),
            |source| source.close(),
        )
    }

    fn spawn<I: Send + 'static>(
        mut source: I,
        buffer_size: i32,
        buffer_count: i32,
        name: Option<&str>,
        probe: Option<fn(&mut I) -> bool>,
        next: fn(&mut I) -> io::Result<Option<T>>,
        close: fn(&mut I),
    ) -> io::Result<Self> {
        if buffer_count <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Must use at least 1 buffer.",
            ));
        }
        if buffer_size <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Buffer size must be at least 1 record.",
            ));
        }
        let number = THREADS_CREATED
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        let name = name
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{}{number}", Self::getThreadNamePrefix()));
        if name.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Thread name contains a null byte",
            ));
        }
        let (sender, blocks) = sync_channel(buffer_count as usize);
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name(name)
            .spawn(move || -> Cleanup {
                // Avoid repeated growth for common batch widths. Bound the
                // initial allocation for wide or sparsely populated batches.
                let hint = (buffer_size as usize).min(8192 / std::mem::size_of::<T>().max(1));
                'producer: loop {
                    let mut values = Vec::new();
                    let mut failure = None;
                    let mut opened = false;
                    let mut terminal = false;
                    for offset in 0..buffer_size {
                        if probe.is_none() && cancel.load(Ordering::Acquire) {
                            break 'producer;
                        }
                        let read = catch_unwind(AssertUnwindSafe(|| {
                            if let Some(has_next) = probe {
                                // readAhead probes once before opening a batch and
                                // once per item. A short batch is not itself EOF.
                                if offset == 0 && !has_next(&mut source) {
                                    return Ok((None, true));
                                }
                                opened = true;
                                if !has_next(&mut source) {
                                    return Ok((None, false));
                                }
                                if cancel.load(Ordering::Acquire) {
                                    return Ok((None, true));
                                }
                            }
                            next(&mut source).map(|item| (item, true))
                        }));
                        match read {
                            Ok(Ok((Some(item), _))) => {
                                if offset == 0 && hint > 4 {
                                    values.reserve_exact(hint);
                                }
                                values.push(item);
                            }
                            Ok(Ok((None, eof))) => {
                                terminal = eof;
                                break;
                            }
                            Ok(Err(error)) => {
                                failure = Some((error.kind(), error.to_string()));
                                break;
                            }
                            Err(panic) => {
                                let message = panic
                                    .downcast_ref::<&str>()
                                    .copied()
                                    .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                                    .unwrap_or("Iterator thread panicked");
                                failure = Some((io::ErrorKind::Other, message.to_owned()));
                                break;
                            }
                        }
                    }
                    // A failure in an already opened block is observable after its
                    // successful prefix. Java may still prefetch another block,
                    // but it never returns those records to the consumer.
                    terminal |= failure.is_some() && !opened;
                    let block = Batch {
                        values: values.into_iter(),
                        failure,
                        terminal,
                    };
                    if sender.send(block).is_err() || terminal {
                        break;
                    }
                }
                Box::new(move || close(&mut source))
            })?;
        Ok(Self {
            blocks: Some(blocks),
            worker: Some(worker),
            stop,
            current: Batch::empty(),
            failed: false,
        })
    }

    pub const fn getThreadNamePrefix() -> &'static str {
        "AsyncBufferedIterator"
    }
}

impl<T> AsyncBufferedIterator<T> {
    /// Java-style lookahead. As in the upstream implementation, an error
    /// received in a completely empty block becomes visible on the next
    /// repeated probe. The native iterator yields it as an error item.
    pub fn hasNext(&mut self) -> io::Result<bool> {
        let blocks = self
            .blocks
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "iterator has been closed"))?;
        if self.current.values.len() == 0 {
            if let Some(error) = self.current.error() {
                return Err(error);
            }
            if !self.current.terminal {
                self.current = blocks
                    .recv()
                    .map_err(|_| io::Error::other("Error reading from background thread"))?;
            }
        }
        Ok(self.current.values.len() != 0)
    }

    pub fn nextOrError(&mut self) -> io::Result<T> {
        self.hasNext()?;
        self.current
            .values
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "next"))
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        CloseableIterator::remove(self)
    }

    /// Stop the producer, discard prefetched records and join the worker.
    /// An in-progress call to a blocking source must return before join can finish.
    pub fn close(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.blocks = None;
        self.current = Batch::empty();
        if let Some(worker) = self.worker.take() {
            if let Ok(cleanup) = worker.join() {
                cleanup();
            }
        }
    }
}

impl<T> Iterator for AsyncBufferedIterator<T> {
    type Item = io::Result<T>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.blocks.is_none() || self.failed {
            return None;
        }
        let result = match self.hasNext() {
            Ok(true) => return self.current.values.next().map(Ok),
            Ok(false) => self.current.error()?,
            Err(error) => error,
        };
        self.failed = true;
        Some(Err(result))
    }
}

impl<T> CloseableIterator for AsyncBufferedIterator<T> {
    fn hasNext(&mut self) -> bool {
        if self.blocks.is_none() || self.failed {
            return false;
        }
        self.hasNext().unwrap_or(true) || self.current.failure.is_some()
    }
    fn close(&mut self) {
        Self::close(self)
    }
}

impl<T> Drop for AsyncBufferedIterator<T> {
    fn drop(&mut self) {
        self.close();
    }
}
