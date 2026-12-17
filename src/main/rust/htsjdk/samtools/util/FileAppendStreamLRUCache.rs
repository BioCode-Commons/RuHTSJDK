/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! Access-ordered cache of buffered append streams. File handles are opened
//! on demand and released when the least recently used entry is evicted.
#![allow(non_snake_case)]

use super::{ResourceLimitedMap, ResourceLimitedMapFunctor};
use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    rc::Rc,
};

type Stream = BufWriter<File>;

// ResourceLimitedMap's callbacks are infallible. Open before insertion so
// a failed open cannot evict an existing handle, and report flush failures
// after the map operation returns.
#[derive(Default)]
struct Pending {
    opened: Option<Stream>,
    failure: Option<io::Error>,
    discard: bool,
}

struct Functor(Rc<RefCell<Pending>>);

impl ResourceLimitedMapFunctor<PathBuf, Option<Stream>> for Functor {
    fn makeValue(&mut self, _file: &PathBuf) -> Option<Stream> {
        self.0.borrow_mut().opened.take()
    }

    fn finalizeValue(&mut self, file: &PathBuf, value: &mut Option<Stream>) {
        let mut stream = value.take().expect("open append stream");
        let mut pending = self.0.borrow_mut();
        if !pending.discard {
            if let Err(error) = stream.flush() {
                pending.failure.get_or_insert_with(|| {
                    io::Error::new(
                        error.kind(),
                        super::super::SAMException::withMessageAndCause(
                            format!("Exception closing FileOutputStream for {}", file.display()),
                            error,
                        ),
                    )
                });
            }
        }
        // Avoid a second write on drop after a failed flush or cancellation.
        drop(stream.into_parts());
    }
}

pub struct FileAppendStreamLRUCache {
    cache: ResourceLimitedMap<PathBuf, Option<Stream>, Functor>,
    pending: Rc<RefCell<Pending>>,
}

impl FileAppendStreamLRUCache {
    pub fn new(cache_size: i32) -> Result<Self, String> {
        let pending = Rc::new(RefCell::new(Pending::default()));
        let cache = ResourceLimitedMap::new(cache_size, Functor(Rc::clone(&pending)))?;
        Ok(Self { cache, pending })
    }

    /// On a miss, open in append mode. A zero-capacity cache opens and
    /// immediately closes the file, returning None.
    pub fn get(&mut self, file: impl AsRef<Path>) -> io::Result<Option<&mut BufWriter<File>>> {
        let file = file.as_ref().to_owned();
        if !self.cache.containsKey(&file) {
            let open = || OpenOptions::new().create(true).append(true).open(&file);
            // HTSJDK retries once after asking the VM to release unused
            // handles. Rust closes unused files when their owners are dropped.
            let handle = open().or_else(|_| open()).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    super::super::SAMException::withMessageAndCause(
                        format!("{}not found", file.display()),
                        e,
                    ),
                )
            })?;
            self.pending.borrow_mut().opened = Some(BufWriter::with_capacity(128 * 1024, handle));
        }
        let stream = self.cache.get(file);
        if let Some(error) = self.pending.borrow_mut().failure.take() {
            return Err(error);
        }
        Ok(stream.and_then(Option::as_mut))
    }

    /// Transfer ownership without flushing or closing the stream.
    pub fn remove(&mut self, file: impl AsRef<Path>) -> Option<BufWriter<File>> {
        self.cache.remove(&file.as_ref().to_owned()).flatten()
    }

    /// Abandon every cached temporary part, including an incomplete first record.
    pub(crate) fn discard_all(&mut self) {
        self.pending.borrow_mut().discard = true;
        self.cache.finalizeAll();
        self.pending.borrow_mut().discard = false;
    }

    pub fn containsKey(&self, file: impl AsRef<Path>) -> bool {
        self.cache.containsKey(&file.as_ref().to_owned())
    }

    /// Flush in order from least to most recently used, then clear the cache.
    pub fn finalizeAll(&mut self) -> io::Result<()> {
        self.cache.finalizeAll();
        match self.pending.borrow_mut().failure.take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    #[test]
    fn failed_eviction_preserves_path_and_cause() {
        let mut cache = FileAppendStreamLRUCache::new(1).unwrap();
        let dir = std::env::temp_dir().join(format!("append-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let first = dir.join("1.tmp");
        let second = dir.join("2.tmp");
        let out = cache.get(&first).unwrap().unwrap();
        // Make the pending flush fail without changing process-wide limits.
        *out.get_mut() = File::open(&first).unwrap();
        out.write_all(b"pending").unwrap();
        let err = cache.get(&second).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("Exception closing FileOutputStream for {}", first.display())
        );
        let cause = err.source().unwrap().downcast_ref::<io::Error>().unwrap();
        assert!(cause.raw_os_error().is_some());
        cache.finalizeAll().unwrap();
        std::fs::remove_file(first).unwrap();
        std::fs::remove_file(second).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
