/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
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

//! FIFO with a resident head, a bounded RAM queue and an append-only
//! spill file. Once polling starts with records on disk, adding is disabled
//! until clear. The spill uses the native TempStreamFactory representation.
#![allow(non_snake_case)]

use super::{
    file_uri, SortingCollectionCodec, TempInputStream, TempOutputStream, TempStreamFactory,
};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const BUFFER_SIZE: i32 = 128 * 1024;
const NO_ADD: &str = "Cannot add to DiskBackedQueue whose canAdd() method returns false";
const DISK_WRITE: &str =
    "Problem writing temporary file. Try setting TMP_DIR to a file system with lots of space.";
const DISK_READ: &str = "DiskBackedQueue encountered an error reading from a file";

struct SpillPath(PathBuf);
impl Drop for SpillPath {
    fn drop(&mut self) {
        if fs::remove_file(&self.0).map_or_else(|e| e.kind() == io::ErrorKind::NotFound, |_| true) {
            super::nio::DeleteOnExitPathHook::forgetRemoved(&self.0);
        }
    }
}

struct Spill {
    // Drop open file handles before removing the path, including on errors.
    output: TempOutputStream<File>,
    input: Option<TempInputStream<File>>,
    path: SpillPath,
}

impl Spill {
    fn create(dirs: &[PathBuf]) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let pid = std::process::id();
        // IOUtil.newTempPath selects a directory by usable space before
        // attempting creation. Failure in that directory must be reported.
        let (last, candidates) = dirs
            .split_last()
            .ok_or_else(|| io::Error::other(DISK_WRITE))?;
        let mut dir = last;
        for candidate in candidates {
            if super::io_util::available_space(candidate)? > super::IOUtil::FIVE_GBS {
                dir = candidate;
                break;
            }
        }
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("diskbackedqueue.{pid}.{id}.tmp"));
            match options.open(&path) {
                Ok(file) => {
                    let _ = super::nio::DeleteOnExitPathHook::add(&path);
                    let path = SpillPath(path);
                    return Ok(Self {
                        output: TempStreamFactory
                            .tryWrapTempOutputStream(file, BUFFER_SIZE)
                            .map_err(io::Error::other)?,
                        input: None,
                        path,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

pub struct DiskBackedQueue<T, C: SortingCollectionCodec<T>> {
    limit: usize,
    head: Option<T>,
    records: VecDeque<T>,
    spill: Option<Spill>,
    can_add: bool,
    disk_count: i32,
    dirs: Vec<PathBuf>,
    codec: C,
}

impl<T, C: SortingCollectionCodec<T>> DiskBackedQueue<T, C> {
    pub fn newInstance<P: AsRef<Path>>(
        codec: C,
        max_records_in_ram: i32,
        dirs: impl IntoIterator<Item = P>,
    ) -> io::Result<Self> {
        Self::newInstanceFromPaths(codec, max_records_in_ram, dirs)
    }
    pub fn newInstanceFromPaths<P: AsRef<Path>>(
        codec: C,
        max_records_in_ram: i32,
        dirs: impl IntoIterator<Item = P>,
    ) -> io::Result<Self> {
        if max_records_in_ram < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "maxRecordsInRamQueue must be >= 0",
            ));
        }
        let dirs = dirs
            .into_iter()
            .map(|dir| dir.as_ref().to_owned())
            .collect::<Vec<_>>();
        if dirs.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "At least one temp directory must be provided.",
            ));
        }
        for dir in &dirs {
            if !dir.exists() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Directory does not exist: {}", file_uri(dir)?),
                ));
            }
            let metadata = fs::metadata(dir)?;
            if !metadata.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::NotADirectory,
                    format!(
                        "Cannot write to directory because it is not a directory: {}",
                        file_uri(dir)?
                    ),
                ));
            }
            if metadata.permissions().readonly() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("Directory exists but is not writable: {}", file_uri(dir)?),
                ));
            }
        }
        Ok(Self {
            limit: (max_records_in_ram as usize).saturating_sub(1),
            head: None,
            records: VecDeque::new(),
            spill: None,
            can_add: true,
            disk_count: 0,
            dirs,
            codec,
        })
    }

    pub fn canAdd(&self) -> bool {
        self.can_add
    }
    pub fn getNumRecordsOnDisk(&self) -> i32 {
        self.disk_count
    }
    /// This flag changes as soon as draining begins, even while the next
    /// record is still resident in RAM.
    pub fn headRecordIsFromDisk(&self) -> bool {
        !self.can_add
    }

    pub fn add(&mut self, record: T) -> io::Result<bool> {
        if !self.can_add {
            return Err(io::Error::other(NO_ADD));
        }
        if self.head.is_none() {
            if self.disk_count > 0 {
                return Err(io::Error::other(
                    "Head record was null but we have records on disk. Bug!",
                ));
            }
            self.head = Some(record);
        } else if self.records.len() == self.limit {
            self.write_record(&record)?;
        } else {
            if self.disk_count > 0 {
                return Err(io::Error::other(
                    "Trying to add records to RAM but there were records on disk. Bug!",
                ));
            }
            self.records.push_back(record);
        }
        Ok(true)
    }
    pub fn offer(&mut self, record: T) -> io::Result<bool> {
        if self.can_add {
            self.add(record)
        } else {
            Ok(false)
        }
    }
    pub fn remove(&mut self) -> io::Result<T> {
        self.poll()?
            .ok_or_else(|| io::Error::other("Attempting to remove() from empty DiskBackedQueue"))
    }
    pub fn poll(&mut self) -> io::Result<Option<T>> {
        if self.head.is_none() {
            return Ok(None);
        }
        let next = if let Some(record) = self.records.pop_front() {
            if self.disk_count > 0 {
                self.can_add = false;
            }
            Some(record)
        } else if let Some(spill) = self.spill.as_mut() {
            self.can_add = false;
            if spill.input.is_none() {
                let file = File::open(&spill.path.0).map_err(read_error)?;
                let reader = TempStreamFactory
                    .tryWrapTempInputStream(file, BUFFER_SIZE)
                    .map_err(io::Error::other)
                    .map_err(read_error)?;
                // A failed callback does not cause another stream setup on retry.
                self.codec.setInputStream(spill.input.insert(reader))?;
            }
            let input = spill
                .input
                .as_mut()
                .ok_or_else(|| io::Error::other(DISK_READ))?;
            let next = self.codec.decode(input)?;
            if next.is_some() {
                self.disk_count = self.disk_count.wrapping_sub(1);
            }
            next
        } else {
            self.can_add = true;
            None
        };
        Ok(std::mem::replace(&mut self.head, next))
    }
    pub fn element(&self) -> io::Result<&T> {
        self.peek()
            .ok_or_else(|| io::Error::other("Attempting to element() from empty DiskBackedQueue"))
    }
    pub fn peek(&self) -> Option<&T> {
        self.head.as_ref()
    }
    pub fn size(&self) -> i32 {
        if self.head.is_none() {
            0
        } else {
            1i32.wrapping_add(self.records.len() as i32)
                .wrapping_add(self.disk_count)
        }
    }
    pub fn isEmpty(&self) -> bool {
        self.head.is_none()
    }
    pub fn addAll(&mut self, values: impl IntoIterator<Item = T>) -> io::Result<bool> {
        for value in values {
            self.add(value)?;
        }
        Ok(true)
    }
    /// HTSJDK 5.0.0 retains the unread disk count after clear. Clearing
    /// partway through a spill consequently leaves the next add in error.
    pub fn clear(&mut self) {
        self.head = None;
        self.records.clear();
        self.spill = None;
        self.can_add = true;
    }

    fn write_record(&mut self, record: &T) -> io::Result<()> {
        if self.spill.is_none() {
            // Install the stream before calling user code. Only failures
            // from file operations receive the temporary-file diagnostic.
            let spill = Spill::create(&self.dirs).map_err(write_error)?;
            self.codec
                .setOutputStream(&mut self.spill.insert(spill).output)?;
        }
        let spill = self
            .spill
            .as_mut()
            .ok_or_else(|| io::Error::other(DISK_WRITE))?;
        self.codec.encode(record, &mut spill.output)?;
        spill.output.flush().map_err(write_error)?;
        self.disk_count = self.disk_count.wrapping_add(1);
        Ok(())
    }

    pub fn removeObject(&mut self, _value: &T) -> Result<bool, &'static str> {
        Err("DiskBackedQueue does not support remove(Object o)")
    }
    pub fn removeAll(&mut self, _values: &[T]) -> Result<bool, &'static str> {
        Err("DiskBackedQueue does not support removeAll(Collection<?> c)")
    }
    pub fn retainAll(&mut self, _values: &[T]) -> Result<bool, &'static str> {
        Err("DiskBackedQueue does not support retainAll(Collection<?> c)")
    }
    pub fn contains(&self, _value: &T) -> Result<bool, &'static str> {
        Err("DiskBackedQueue does not support contains(Object o)")
    }
    pub fn containsAll(&self, _values: &[T]) -> Result<bool, &'static str> {
        Err("DiskBackedQueue does not support containsAll(Collection<?> c)")
    }
    pub fn iterator(&self) -> Result<std::collections::vec_deque::Iter<'_, T>, &'static str> {
        Err("DiskBackedQueue does not support iterator()")
    }
    pub fn toArray(&self) -> Result<Vec<T>, &'static str> {
        Err("DiskBackedQueue does not support toArray()")
    }
    pub fn toArrayInto<U>(&self, _dest: &mut [U]) -> Result<Vec<U>, &'static str> {
        Err("DiskBackedQueue does not support toArray(T1[] a)")
    }
}
fn write_error(e: io::Error) -> io::Error {
    io::Error::new(e.kind(), DISK_WRITE)
}
fn read_error(e: io::Error) -> io::Error {
    io::Error::new(e.kind(), DISK_READ)
}
