/*
 * The MIT License
 *
 * Copyright (c) 2019 The Broad Institute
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

//! BGZF output for concatenating streams without an intervening EOF marker.
#![allow(non_snake_case)]

use super::{BgzfOutput, BlockCompressedOutputStream, LocationAware};
use std::{
    io::{self, Write},
    ops::{Deref, DerefMut},
};

/// Explicit `close()` flushes data and releases the destination. As in the
/// HTSJDK subclass, that overload does not finalize an attached indexer.
/// Use `closeWithTerminator(false)` to write the index as well.
pub struct TerminatorlessBlockCompressedOutputStream<'a>(BlockCompressedOutputStream<'a>);

impl<'a> TerminatorlessBlockCompressedOutputStream<'a> {
    pub fn new(output: impl Write + 'a) -> io::Result<Self> {
        let mut stream = BlockCompressedOutputStream::new(output, None)?;
        stream.terminatorless = true;
        Ok(Self(stream))
    }

    pub fn close(&mut self) -> io::Result<()> {
        self.0.close()
    }

    /// The inherent method preserves the whole-array contract of the base writer.
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write(bytes)
    }
}

impl<'a> From<TerminatorlessBlockCompressedOutputStream<'a>> for BgzfOutput<'a> {
    fn from(stream: TerminatorlessBlockCompressedOutputStream<'a>) -> Self {
        stream.0.into()
    }
}

impl<'a> Deref for TerminatorlessBlockCompressedOutputStream<'a> {
    type Target = BlockCompressedOutputStream<'a>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for TerminatorlessBlockCompressedOutputStream<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl LocationAware for TerminatorlessBlockCompressedOutputStream<'_> {
    fn getPosition(&self) -> i64 {
        self.0.getPosition()
    }
}

impl Write for TerminatorlessBlockCompressedOutputStream<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        Write::write(&mut self.0, bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
