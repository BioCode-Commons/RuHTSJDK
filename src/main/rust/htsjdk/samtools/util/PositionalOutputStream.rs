/*
 * Copyright (c) 2012 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Output stream with signed Java long byte positions. The inherent methods
//! and `Write::write_all` count attempted writes. A partial `Write::write`
//! counts the accepted prefix so a retry can continue at the correct offset.
#![allow(non_snake_case)]

use super::LocationAware;
use std::io::{self, Write};

pub struct PositionalOutputStream<W: Write> {
    output: Option<W>,
    position: i64,
}

impl<W: Write> PositionalOutputStream<W> {
    pub fn new(output: W) -> Self {
        Self {
            output: Some(output),
            position: 0,
        }
    }

    fn output(&mut self) -> io::Result<&mut W> {
        self.output
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))
    }

    /// Java write(byte[]).
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writeRange(bytes, 0, bytes.len())
    }

    /// Java write(byte[], startIndex, numBytes) advances the count before delegation.
    pub fn writeRange(
        &mut self,
        bytes: &[u8],
        start_index: usize,
        num_bytes: usize,
    ) -> io::Result<()> {
        self.position = self.position.wrapping_add(num_bytes as i64);
        let data = bytes
            .get(start_index..)
            .and_then(|s| s.get(..num_bytes))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid byte range"))?;
        self.output()?.write_all(data)
    }

    /// Java write(int) writes the low eight bits.
    pub fn writeByte(&mut self, value: i32) -> io::Result<()> {
        self.write(&[value as u8])
    }

    pub fn getPosition(&self) -> i64 {
        self.position
    }

    /// The inherited Java OutputStream.flush() is a no-op. For a Rust sink,
    /// call `Write::flush` to forward the operation to the underlying writer.
    pub fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }

    pub fn close(&mut self) -> io::Result<()> {
        if let Some(output) = self.output.as_mut() {
            output.flush()?;
            self.output = None;
        }
        Ok(())
    }
}

impl<W: Write> LocationAware for PositionalOutputStream<W> {
    fn getPosition(&self) -> i64 {
        self.position
    }
}

impl<W: Write> Write for PositionalOutputStream<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // A caller retrying a short write needs the committed prefix length.
        let n = self.output()?.write(bytes)?;
        self.position = self.position.wrapping_add(n as i64);
        Ok(n)
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writeRange(bytes, 0, bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output()?.flush()
    }
}
