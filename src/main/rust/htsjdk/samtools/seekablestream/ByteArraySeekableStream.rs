/*
 * The MIT License
 *
 * Copyright (c) 2015 The Broad Institute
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

//! Array-backed input supporting positions beyond the end of the array.
#![allow(non_snake_case)]
use super::seekable_stream::{impl_seekable_io, invalid, range};
use super::SeekableStream;
use std::io;

pub struct ByteArraySeekableStream<T = Vec<u8>> {
    bytes: Option<T>,
    position: i64,
    mark: Option<i64>,
}

impl<T: AsRef<[u8]>> ByteArraySeekableStream<T> {
    pub fn new(bytes: T) -> Self {
        Self::fromNullable(Some(bytes))
    }
    pub fn fromNullable(bytes: Option<T>) -> Self {
        Self {
            bytes,
            position: 0,
            mark: None,
        }
    }
    fn data(&self) -> io::Result<&[u8]> {
        self.bytes
            .as_ref()
            .map(AsRef::as_ref)
            .ok_or_else(|| invalid("NullPointerException"))
    }
}

impl<T: AsRef<[u8]>> SeekableStream for ByteArraySeekableStream<T> {
    fn length(&self) -> io::Result<i64> {
        Ok(self.data()?.len() as i64)
    }
    fn position(&self) -> io::Result<i64> {
        Ok(self.position)
    }
    fn eof(&self) -> io::Result<bool> {
        Ok(self.position >= self.length()?)
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn getSource(&self) -> Option<&str> {
        None
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        if position < 0 {
            return Err(invalid(format!(
                "Cannot seek to a negative position, position={position}."
            )));
        }
        self.position = position;
        Ok(())
    }
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        length: i32,
    ) -> io::Result<i32> {
        let output = range(buffer, offset, length)?;
        if self.eof()? {
            return Ok(-1);
        }
        let remaining = &self.data()?[self.position as usize..];
        let n = output.len().min(remaining.len());
        output[..n].copy_from_slice(&remaining[..n]);
        self.position += n as i64;
        Ok(n as i32)
    }
    fn close(&mut self) -> io::Result<()> {
        self.bytes = None;
        self.position = -1;
        Ok(())
    }
}
impl_seekable_io!(ByteArraySeekableStream<T>, <T: AsRef<[u8]>>);
