/*
 * The MIT License
 *
 * Copyright (c) 2011 The Broad Institute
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

//! Temporary stream adapters using HTSJDK's uncompressed fallback.
//! Spill files are private to a sorter and never require a JVM or Snappy.
#![allow(non_snake_case)]

use std::io::{BufReader, BufWriter, Read, Write};

#[derive(Clone, Copy, Debug, Default)]
pub struct TempStreamFactory;

impl TempStreamFactory {
    pub fn new() -> Self {
        Self
    }

    /// Use the Read interface, with buffering disabled for nonpositive sizes.
    pub fn wrapTempInputStream<R: Read>(&self, input: R, buffer_size: i32) -> BufReader<R> {
        BufReader::with_capacity(buffer_size.max(0) as usize, input)
    }

    /// The caller must flush to propagate delayed write errors.
    pub fn wrapTempOutputStream<W: Write>(&self, output: W, buffer_size: i32) -> BufWriter<W> {
        BufWriter::with_capacity(buffer_size.max(0) as usize, output)
    }
}
