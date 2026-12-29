/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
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
//! The memory that data of a size stated by a file may take. There is no counterpart in
//! HTSJDK, where the heap of the JVM sets this limit.
//!
//! A damaged file can state almost any size. Without a limit, a few wrong bytes would make
//! this process allocate gigabytes, and an allocation that fails would abort it. An
//! application that stands for a Java program calls [`request`] with the heap of that
//! program. A larger array, or too many of them, then ends in the exception of the JVM. Without
//! a request only a failed allocation does.

use crate::htsjdk::samtools::{cram::r#ref::shared_contigs, SAMException};
use std::{
    io,
    sync::{
        atomic::{AtomicU64, Ordering},
        LazyLock, OnceLock,
    },
};

/// What fits into the heap of a JVM, in bytes.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// One array. With the serial collector it has to fit into the old generation.
    pub array: u64,
    /// All arrays together.
    pub heap: u64,
    /// Contigs of reference sequences that stay in memory without a user, because they could be
    /// needed again. They also give way to the arrays above.
    pub reuse: u64,
}

static LIMITS: OnceLock<LazyLock<Limits>> = OnceLock::new();
/// Bytes of all counted arrays that are in use.
static USED: AtomicU64 = AtomicU64::new(0);

/// Set the function that gives the limits. It is called once, when a size is first counted,
/// because a JVM does not change its heap either. Returns false if limits have been set before.
pub fn request(limits: fn() -> Limits) -> bool {
    LIMITS.set(LazyLock::new(limits)).is_ok()
}

fn limits() -> Limits {
    let none = Limits {
        array: u64::MAX,
        heap: u64::MAX,
        reuse: 1 << 30,
    };
    LIMITS.get().map_or(none, |limits| **limits)
}

/// Room for some arrays, until this is dropped.
#[derive(Debug, Default)]
pub(crate) struct Reserved(u64);
impl Reserved {
    /// Fail as a JVM does whose heap cannot hold one more array of `size` bytes.
    pub(crate) fn add(&mut self, size: usize) -> io::Result<()> {
        let (size, limits) = (size as u64, limits());
        self.0 += size;
        let used = USED.fetch_add(size, Ordering::Relaxed) + size;
        if size > limits.array || used > limits.heap {
            return Err(exhausted());
        }
        shared_contigs::shrink(limits.heap - used);
        Ok(())
    }
}
impl Drop for Reserved {
    fn drop(&mut self) {
        USED.fetch_sub(self.0, Ordering::Relaxed);
    }
}

/// Room for one array.
pub(crate) fn reserve(size: usize) -> io::Result<Reserved> {
    let mut reserved = Reserved::default();
    reserved.add(size)?;
    Ok(reserved)
}

/// Fail as a JVM does before it allocates the stated length of a record or text. This library
/// lets such data grow as they arrive.
pub(crate) fn check(size: usize) -> io::Result<()> {
    // HotSpot refuses arrays of the two largest sizes without trying.
    if size > i32::MAX as usize - 2 {
        return Err(out_of_memory("Requested array size exceeds VM limit"));
    }
    if size > 1 << 16 {
        reserve(size)?;
    }
    Ok(())
}

/// Fail as a JVM does before it makes a list for `count` objects. The references take 4 bytes
/// each with a heap below 32 GiB.
pub(crate) fn check_list(count: i32) -> io::Result<()> {
    let count = count.max(0) as usize;
    if count > i32::MAX as usize - 2 {
        return check(count);
    }
    if count > 1 << 14 {
        reserve(4 * count)?;
    }
    Ok(())
}

/// Fail as a JVM does before it makes an array of `count` numbers of 8 bytes.
pub(crate) fn check_longs(count: i32) -> io::Result<()> {
    let count = count.max(0) as usize;
    if count > i32::MAX as usize - 2 {
        return check(count);
    }
    if count > 1 << 13 {
        reserve(8 * count)?;
    }
    Ok(())
}

/// A stream into memory that ends as the one of Java if it does not fit into the heap.
#[derive(Default)]
pub(crate) struct Memory(pub(crate) Vec<u8>);

impl io::Write for Memory {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let needed = self.0.len() + bytes.len();
        if needed > self.0.capacity() {
            let size = needed.max(2 * self.0.capacity());
            check(size)?;
            self.0
                .try_reserve_exact(size - self.0.len())
                .map_err(|_| exhausted())?;
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// How many objects of `size` bytes fit into the heap of a JVM.
pub(super) fn capacity(size: u64) -> u64 {
    limits().heap / size
}

/// Fail as a JVM does whose heap is too small for objects of `size` bytes that it needs at once.
pub(crate) fn fits(size: u64) -> io::Result<()> {
    if size > limits().heap {
        return Err(exhausted());
    }
    Ok(())
}

/// Free contigs that nobody uses before data of a stated size are decoded. An array that grows
/// can need twice its size for a moment. A wrong size costs only time here.
pub(crate) fn make_room(size: usize) {
    let taken = USED.load(Ordering::Relaxed).saturating_add(2 * size as u64);
    shared_contigs::shrink(limits().heap.saturating_sub(taken));
}

/// See [`Limits::reuse`].
pub(crate) fn for_reuse() -> u64 {
    limits().reuse
}

/// Whether HTSJDK can read a line of this length from one block. It keeps several copies of
/// the line. With heaps from 40 MiB to 3 GiB, the JVM ran out of memory at 10 to 30% of the
/// heap, depending on the reader and on how its line buffer had grown.
pub(super) fn holds_line(length: usize) -> bool {
    length as u64 <= limits().array / 10 * 3
}

/// Fill `bytes` with `size` zeros.
pub(super) fn zeroed(bytes: &mut Vec<u8>, size: usize) -> io::Result<()> {
    if bytes.capacity() < size {
        *bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| exhausted())?;
    }
    bytes.clear();
    bytes.resize(size, 0);
    Ok(())
}

pub(crate) fn exhausted() -> io::Error {
    out_of_memory("Java heap space")
}

fn out_of_memory(message: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::OutOfMemory,
        SAMException::withClassName("java.lang.OutOfMemoryError", message),
    )
}
