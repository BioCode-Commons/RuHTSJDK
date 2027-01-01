/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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
 */

//! Read the same bounded windows as HTSJDK's legacy file-channel example.
//! Each window uses safe sequential reads rather than an unsafe OS mapping.
#![allow(non_snake_case)]

use std::{
    fs::File,
    io::{self, Read, Write},
};

pub struct TimeChannel;
impl TimeChannel {
    pub fn main(args: &[String]) -> io::Result<()> {
        Self::mainTo(args, io::stdout(), io::stderr())
    }

    pub(crate) fn mainTo(
        args: &[String],
        mut out: impl Write,
        mut err: impl Write,
    ) -> io::Result<()> {
        let path = args.first().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Index 0 out of bounds for length 0",
            )
        })?;
        let mut input = File::open(path)?;
        let size = input.metadata()?.len();
        let mut buf = vec![0; 64 * 1024];
        let mut total = 0;
        while total < size {
            let window = (size - total).min(1 << 30);
            writeln!(err, "mappedOffset: {total}; mappedSize: {window}")?;
            writeln!(err, "fileSize: {size}; totalBytesRead: {total}")?;
            let end = total + window;
            while total < end {
                let len = (end - total).min(buf.len() as u64) as usize;
                input.read_exact(&mut buf[..len])?;
                total += len as u64;
            }
        }
        writeln!(out, "Total bytes: {total}")
    }
}
