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
use java_behavior::stream_buffering::{Available, BufferedInput};
use std::io::{self, Read};

pub struct SeekableBufferedStream<S> {
    /// `ExtBufferedInputStream` over the wrapped stream.
    buffered: BufferedInput<Wrapped<S>>,
    position: i64,
    mark: Option<i64>,
}

/// The wrapped stream as an `InputStream`.
struct Wrapped<S>(S);

impl<S: SeekableStream> Read for Wrapped<S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        Ok(self.0.readBuffer(out)?.max(0) as usize)
    }
}
impl<S: SeekableStream> Available for Wrapped<S> {
    fn available(&mut self) -> io::Result<usize> {
        Ok(self.0.available()?.max(0) as usize)
    }
}

impl<S: SeekableStream> SeekableBufferedStream<S> {
    pub const DEFAULT_BUFFER_SIZE: i32 = 512000;

    pub fn new(stream: S) -> Self {
        Self::withBufferSize(stream, Self::DEFAULT_BUFFER_SIZE).expect("the size is positive")
    }
    pub fn withBufferSize(stream: S, size: i32) -> io::Result<Self> {
        if size <= 0 {
            return Err(invalid("Buffer size <= 0"));
        }
        Ok(Self {
            buffered: BufferedInput::new(Wrapped(stream), size as usize)?,
            position: 0,
            mark: None,
        })
    }
    fn wrapped(&self) -> &S {
        &self.buffered.get_ref().0
    }
    fn seek_internal(&mut self, position: i64) -> io::Result<()> {
        self.buffered.get_mut().0.seek(position)?;
        self.buffered.discard();
        self.position = position;
        Ok(())
    }
}

impl<S: SeekableStream> SeekableStream for SeekableBufferedStream<S> {
    fn length(&self) -> io::Result<i64> {
        self.wrapped().length()
    }
    fn position(&self) -> io::Result<i64> {
        Ok(self.position)
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn getSource(&self) -> Option<&str> {
        self.wrapped().getSource()
    }
    fn eof(&self) -> io::Result<bool> {
        Ok(self.position >= self.length()?)
    }
    fn skip(&mut self, count: i64) -> io::Result<i64> {
        if count < self.buffered.buffered().len() as i64 {
            let skipped = self.buffered.skip(count.max(0) as u64)? as i64;
            self.position = self.position.wrapping_add(skipped);
            Ok(skipped)
        } else {
            self.seek_internal(self.position.wrapping_add(count))?;
            Ok(count)
        }
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        if position == self.position {
            return Ok(());
        }
        let delta = position.wrapping_sub(self.position);
        if self.buffered.change_position(delta) {
            self.position = position;
            Ok(())
        } else {
            self.seek_internal(position)
        }
    }
    fn read(&mut self) -> io::Result<i32> {
        let byte = self.buffered.read_byte()?;
        // The single-byte overload advances the cursor even when returning -1.
        self.position = self.position.wrapping_add(1);
        Ok(byte.map_or(-1, i32::from))
    }
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        length: i32,
    ) -> io::Result<i32> {
        let dst = range(buffer, offset, length)?;
        let mut n = self.buffered.read(dst)?;
        if n == 0 {
            return Ok(if dst.is_empty() { 0 } else { -1 });
        }
        if n < dst.len() {
            n += self.buffered.read(&mut dst[n..])?;
        }
        self.position = self.position.wrapping_add(n as i64);
        Ok(n as i32)
    }
    fn close(&mut self) -> io::Result<()> {
        self.buffered.get_mut().0.close()
    }
}
impl_seekable_io!(SeekableBufferedStream<S>, <S: SeekableStream>);
