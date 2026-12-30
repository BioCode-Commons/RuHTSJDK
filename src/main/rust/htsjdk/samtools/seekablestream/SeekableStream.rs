/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! Random-access input with HTSJDK's signed positions and end-of-stream results.
#![allow(non_snake_case)]

use std::io::{self, ErrorKind, Read, SeekFrom};
use std::sync::{Arc, Mutex, Weak};

/// Java overloads are named `read` for one unsigned byte, `readBuffer` for a
/// whole array and `readRange` for a slice of an array. EOF is -1. Concrete
/// streams also implement Rust's standard byte-oriented Read and Seek traits.
pub trait SeekableStream {
    fn length(&self) -> io::Result<i64>;
    fn position(&self) -> io::Result<i64>;
    fn seek(&mut self, position: i64) -> io::Result<()>;
    fn close(&mut self) -> io::Result<()>;
    fn eof(&self) -> io::Result<bool>;
    fn getSource(&self) -> Option<&str>;

    /// Storage for the optional position saved by mark.
    #[doc(hidden)]
    fn mark_slot(&mut self) -> &mut Option<i64>;

    /// Java read(byte[], int, int) with an explicitly nullable destination.
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        length: i32,
    ) -> io::Result<i32>;

    fn readRange(&mut self, buffer: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.readNullable(Some(buffer), offset, length)
    }

    fn readBuffer(&mut self, buffer: &mut [u8]) -> io::Result<i32> {
        let n = array_len(buffer)?;
        self.readRange(buffer, 0, n)
    }

    /// Read once from the underlying byte channel when the provider exposes
    /// short reads. This models Files.newInputStream separately from
    /// SeekablePathStream, whose array overload fills the requested range.
    fn readChannel(&mut self, buffer: &mut [u8]) -> io::Result<i32> {
        self.readBuffer(buffer)
    }

    fn read(&mut self) -> io::Result<i32> {
        let mut byte = [0];
        match self.readRange(&mut byte, 0, 1)? {
            1 => Ok(i32::from(byte[0])),
            result => Ok(result),
        }
    }

    /// Default InputStream.skip consumes at most the available input.
    /// This interface follows Java's signed read count. A zero-byte
    /// read leaves the same request pending in both skip and readFully.
    fn skip(&mut self, count: i64) -> io::Result<i64> {
        if count <= 0 {
            return Ok(0);
        }
        let mut storage = [0u8; 2048];
        // InputStream passes the same min(request, 2048) array to every read.
        let buffer = &mut storage[..count.min(2048) as usize];
        let mut skipped = 0;
        while skipped < count {
            let n = self.readRange(buffer, 0, (count - skipped).min(2048) as i32)?;
            if n < 0 {
                break;
            }
            skipped += i64::from(n);
        }
        Ok(skipped)
    }

    fn readFully(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        let len = array_len(buffer)?;
        let mut n = 0;
        while n < len {
            let count = self.readRange(buffer, n, len - n)?;
            if count < 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            n += count;
        }
        Ok(())
    }

    fn available(&self) -> io::Result<i32> {
        if self.eof()? {
            return Ok(0);
        }
        Ok(self
            .length()?
            .wrapping_sub(self.position()?)
            .clamp(0, i64::from(i32::MAX)) as i32)
    }

    /// A closed channel leaves any previous mark intact. The limit is ignored.
    fn mark(&mut self, _readlimit: i32) -> io::Result<()> {
        match self.position() {
            Ok(pos) => *self.mark_slot() = Some(pos),
            Err(e) if e.kind() == ErrorKind::NotConnected => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    fn reset(&mut self) -> io::Result<()> {
        let target = self.mark_slot().unwrap_or(0);
        self.seek(target)
    }

    fn markSupported(&self) -> bool {
        true
    }
}

// Forward each overload to the underlying stream, including overrides for
// range reads and mark/reset. Both borrowed and owned wrappers retain state.
macro_rules! forward_seekable {
    ($receiver:ty) => {
        impl<T: SeekableStream + ?Sized> SeekableStream for $receiver {
            fn length(&self) -> io::Result<i64> {
                (**self).length()
            }
            fn position(&self) -> io::Result<i64> {
                (**self).position()
            }
            fn seek(&mut self, position: i64) -> io::Result<()> {
                (**self).seek(position)
            }
            fn close(&mut self) -> io::Result<()> {
                (**self).close()
            }
            fn eof(&self) -> io::Result<bool> {
                (**self).eof()
            }
            fn getSource(&self) -> Option<&str> {
                (**self).getSource()
            }
            fn mark_slot(&mut self) -> &mut Option<i64> {
                (**self).mark_slot()
            }
            fn readNullable(
                &mut self,
                buffer: Option<&mut [u8]>,
                offset: i32,
                length: i32,
            ) -> io::Result<i32> {
                (**self).readNullable(buffer, offset, length)
            }
            fn read(&mut self) -> io::Result<i32> {
                (**self).read()
            }
            fn readBuffer(&mut self, buffer: &mut [u8]) -> io::Result<i32> {
                (**self).readBuffer(buffer)
            }
            fn readChannel(&mut self, buffer: &mut [u8]) -> io::Result<i32> {
                (**self).readChannel(buffer)
            }
            fn skip(&mut self, count: i64) -> io::Result<i64> {
                (**self).skip(count)
            }

            fn readRange(
                &mut self,
                buffer: &mut [u8],
                offset: i32,
                length: i32,
            ) -> io::Result<i32> {
                (**self).readRange(buffer, offset, length)
            }
            fn readFully(&mut self, buffer: &mut [u8]) -> io::Result<()> {
                (**self).readFully(buffer)
            }
            fn available(&self) -> io::Result<i32> {
                (**self).available()
            }
            fn mark(&mut self, limit: i32) -> io::Result<()> {
                (**self).mark(limit)
            }
            fn reset(&mut self) -> io::Result<()> {
                (**self).reset()
            }
            fn markSupported(&self) -> bool {
                (**self).markSupported()
            }
        }
    };
}
forward_seekable!(Box<T>);
forward_seekable!(&mut T);

pub(super) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message.into())
}

pub(super) fn array_len(buffer: &[u8]) -> io::Result<i32> {
    i32::try_from(buffer.len()).map_err(|_| invalid("Array exceeds Java int range"))
}

pub(super) fn range(buffer: Option<&mut [u8]>, offset: i32, length: i32) -> io::Result<&mut [u8]> {
    buffer
        .ok_or_else(|| invalid("NullPointerException"))?
        .get_mut(offset as usize..)
        .and_then(|rest| rest.get_mut(..length as usize))
        .ok_or_else(|| invalid("IndexOutOfBoundsException"))
}

pub(super) fn read_file<R: Read + ?Sized>(
    reader: &mut R,
    output: &mut [u8],
    full: bool,
) -> io::Result<i32> {
    let mut n = 0;
    while n < output.len() {
        match reader.read(&mut output[n..]) {
            Ok(0) if n == 0 => return Ok(-1),
            Ok(0) => break,
            Ok(count) => n += count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
        if !full {
            break;
        }
    }
    Ok(n as i32)
}

pub(super) fn seek_target(start: i64, offset: i64) -> io::Result<u64> {
    u64::try_from(start.wrapping_add(offset)).map_err(|_| invalid("Negative position"))
}

pub(super) fn native_read(stream: &mut dyn SeekableStream, buffer: &mut [u8]) -> io::Result<usize> {
    if buffer.is_empty() {
        return Ok(0);
    }
    let length = buffer.len().min(i32::MAX as usize) as i32;
    Ok(stream.readRange(buffer, 0, length)?.max(0) as usize)
}

pub(super) fn native_seek(stream: &mut dyn SeekableStream, target: SeekFrom) -> io::Result<u64> {
    let position = match target {
        SeekFrom::Start(pos) => pos,
        SeekFrom::Current(delta) => seek_target(stream.position()?, delta)?,
        SeekFrom::End(delta) => seek_target(stream.length()?, delta)?,
    };
    let pos = i64::try_from(position).map_err(|_| invalid("Position exceeds Java long range"))?;
    stream.seek(pos)?;
    u64::try_from(stream.position()?).map_err(|_| invalid("Negative position"))
}

// Keep Rust's zero-byte EOF and absolute seek return convention separate
// from HTSJDK's Java signatures.
macro_rules! impl_seekable_io {
    ($ty:ty, $($generics:tt)*) => {
        impl $($generics)* std::io::Read for $ty {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                super::seekable_stream::native_read(self, buffer)
            }
        }
        impl $($generics)* std::io::Seek for $ty {
            fn seek(&mut self, target:std::io::SeekFrom) -> std::io::Result<u64> {
                super::seekable_stream::native_seek(self,target)
            }
        }
    };
}
pub(super) use impl_seekable_io;

// Each file-backed stream class owns a separate registry. Weak entries allow
// normal Rust drop to release a file without waiting for closeAllInstances.
type Slot<T> = Mutex<Option<T>>;

pub(super) struct Registry<T>(Mutex<Vec<Weak<Slot<T>>>>);

impl<T: 'static> Registry<T> {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    pub(super) fn open(&'static self, value: T) -> Handle<T> {
        let slot = Arc::new(Mutex::new(Some(value)));
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::downgrade(&slot));
        Handle {
            slot,
            registry: self,
        }
    }

    pub(super) fn close_all(&self) {
        let streams = std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()));
        for slot in streams.into_iter().filter_map(|s| s.upgrade()) {
            let value = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            drop(value);
        }
    }
}

pub(super) struct Handle<T: 'static> {
    slot: Arc<Slot<T>>,
    registry: &'static Registry<T>,
}
impl<T: 'static> Handle<T> {
    pub(super) fn with<V>(&self, f: impl FnOnce(&mut T) -> io::Result<V>) -> io::Result<V> {
        self.with_closed(f, || {
            io::Error::new(ErrorKind::NotConnected, "ClosedChannelException")
        })
    }
    pub(super) fn with_closed<V>(
        &self,
        f: impl FnOnce(&mut T) -> io::Result<V>,
        closed: impl FnOnce() -> io::Error,
    ) -> io::Result<V> {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        f(slot.as_mut().ok_or_else(closed)?)
    }
    pub(super) fn close(&self) {
        let value = self.slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if value.is_some() {
            self.registry
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|entry| entry.as_ptr() != Arc::as_ptr(&self.slot));
        }
    }
}

impl<T: 'static> Drop for Handle<T> {
    fn drop(&mut self) {
        self.close();
    }
}
