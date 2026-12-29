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

//! A logical cursor over a seekable input and a reusable read-ahead buffer.
#![allow(non_snake_case)]
use super::seekable_stream::{impl_seekable_io, invalid, range};
use super::SeekableStream;
use std::io;

pub struct SeekableBufferedStream<S> {
    inner: S,
    position: i64,
    mark: Option<i64>,
    buffer: Vec<u8>,
    pos: usize,
    count: usize,
}

impl<S: SeekableStream> SeekableBufferedStream<S> {
    pub const DEFAULT_BUFFER_SIZE: i32 = 512000;

    pub fn new(stream: S) -> Self {
        Self::buffered(stream, Self::DEFAULT_BUFFER_SIZE as usize)
    }
    pub fn withBufferSize(stream: S, size: i32) -> io::Result<Self> {
        if size <= 0 {
            return Err(invalid("Buffer size <= 0"));
        }
        Ok(Self::buffered(stream, size as usize))
    }
    fn buffered(inner: S, size: usize) -> Self {
        Self {
            inner,
            position: 0,
            mark: None,
            buffer: vec![0; size],
            pos: 0,
            count: 0,
        }
    }
    fn seek_internal(&mut self, position: i64) -> io::Result<()> {
        self.inner.seek(position)?;
        self.pos = 0;
        self.count = 0;
        self.position = position;
        Ok(())
    }
    fn fill(&mut self) -> io::Result<()> {
        self.pos = 0;
        self.count = 0;
        let len = self.buffer.len() as i32;
        self.count = self.inner.readRange(&mut self.buffer, 0, len)?.max(0) as usize;
        Ok(())
    }
    // BufferedInputStream bypasses its buffer for large reads, then checks
    // available() before attempting another read to satisfy a short result.
    fn buffered_read(&mut self, dst: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        let mut n = 0;
        while n < length as usize {
            let start = offset as usize + n;
            let remaining = length as usize - n;
            if self.pos == self.count && remaining >= self.buffer.len() {
                // Java passes the original destination and cumulative offset
                // to the underlying stream, including after a short read.
                let count = self.inner.readRange(dst, start as i32, remaining as i32)?;
                if count <= 0 {
                    return Ok(if n == 0 { count } else { n as i32 });
                }
                n += count as usize;
            } else {
                if self.pos == self.count {
                    self.fill()?;
                }
                if self.pos == self.count {
                    return Ok(if n == 0 { -1 } else { n as i32 });
                }
                let count = remaining.min(self.count - self.pos);
                dst[start..start + count].copy_from_slice(&self.buffer[self.pos..self.pos + count]);
                self.pos += count;
                n += count;
            }
            if n < length as usize && self.inner.available()? <= 0 {
                break;
            }
        }
        Ok(n as i32)
    }
}

impl<S: SeekableStream> SeekableStream for SeekableBufferedStream<S> {
    fn length(&self) -> io::Result<i64> {
        self.inner.length()
    }
    fn position(&self) -> io::Result<i64> {
        Ok(self.position)
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn getSource(&self) -> Option<&str> {
        self.inner.getSource()
    }
    fn eof(&self) -> io::Result<bool> {
        Ok(self.position >= self.length()?)
    }
    fn skip(&mut self, count: i64) -> io::Result<i64> {
        if count < (self.count - self.pos) as i64 {
            let n = count.max(0);
            self.pos += n as usize;
            self.position = self.position.wrapping_add(n);
            Ok(n)
        } else {
            self.seek_internal(self.position.wrapping_add(count))?;
            Ok(count)
        }
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        if position == self.position {
            return Ok(());
        }
        let target = (self.pos as i64).wrapping_add(position.wrapping_sub(self.position));
        if target >= 0 && target < self.count as i64 {
            self.pos = target as usize;
            self.position = position;
            Ok(())
        } else {
            self.seek_internal(position)
        }
    }
    fn read(&mut self) -> io::Result<i32> {
        if self.pos == self.count {
            self.fill()?;
        }
        // The single-byte overload advances the cursor even when returning -1.
        self.position = self.position.wrapping_add(1);
        if self.pos == self.count {
            return Ok(-1);
        }
        let byte = self.buffer[self.pos];
        self.pos += 1;
        Ok(i32::from(byte))
    }
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        length: i32,
    ) -> io::Result<i32> {
        let dst = buffer.ok_or_else(|| invalid("NullPointerException"))?;
        range(Some(dst), offset, length)?;
        offset
            .checked_add(length)
            .ok_or_else(|| invalid("IndexOutOfBoundsException"))?;
        let mut n = self.buffered_read(dst, offset, length)?;
        if n > 0 {
            if n < length {
                let extra = self.buffered_read(dst, offset + n, length - n)?;
                n += extra.max(0);
            }
            self.position = self.position.wrapping_add(i64::from(n));
        }
        Ok(n)
    }
    fn close(&mut self) -> io::Result<()> {
        self.inner.close()
    }
}
impl_seekable_io!(SeekableBufferedStream<S>, <S: SeekableStream>);
