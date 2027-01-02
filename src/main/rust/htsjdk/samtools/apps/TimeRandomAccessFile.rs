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

//! Sequential throughput example with a final short read at end of file.
#![allow(non_snake_case)]

use std::{
    fs::File,
    io::{self, Read, Write},
};

pub struct TimeRandomAccessFile;
impl TimeRandomAccessFile {
    pub fn main(args: &[String]) -> io::Result<()> {
        Self::mainTo(args, io::stdout())
    }

    pub(crate) fn mainTo(args: &[String], mut out: impl Write) -> io::Result<()> {
        let path = args.first().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Index 0 out of bounds for length 0",
            )
        })?;
        let mut file = File::open(path)?;
        let mut buf = vec![0; 64 * 1024];
        let mut total = 0u64;
        loop {
            let count = Self::readBytes(&mut file, &mut buf)?;
            if count == 0 {
                break;
            }
            total += count as u64;
        }
        writeln!(out, "Total bytes: {total}")
    }

    fn readBytes(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
        let mut total = 0;
        while total < buf.len() {
            match file.read(&mut buf[total..]) {
                Ok(0) => break,
                Ok(n) => total += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(total)
    }
}
