/*
 * Copyright (c) 2010, The Broad Institute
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
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */

//! Measure repeated loads of each supplied index.
#![allow(non_snake_case)]

use crate::htsjdk::tribble::index::IndexFactory;
use std::{
    io::{self, Write},
    time::Instant,
};

pub struct ProfileIndexReading;
impl ProfileIndexReading {
    pub fn main(args: &[String]) -> io::Result<i32> {
        Self::mainTo(args, io::stdout())
    }

    pub fn mainTo(args: &[String], mut out: impl Write) -> io::Result<i32> {
        if args.len() < 2 {
            return Ok(Self::printUsage());
        }
        let n: i32 = args[0].parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("For input string: \"{}\"", args[0]),
            )
        })?;
        for path in &args[1..] {
            writeln!(out, "Reading {path}")?;
            let start = Instant::now();
            for i in 0..n {
                writeln!(out, "  iteration {i}")?;
                IndexFactory::loadIndex(path)?;
            }
            let hundredths = (start.elapsed().as_millis() + 5) / 10;
            writeln!(
                out,
                "Runtime {path} {}.{:02}",
                hundredths / 100,
                hundredths % 100
            )?;
        }
        Ok(0)
    }

    pub fn printUsage() -> i32 {
        crate::err_println!("Usage: java -jar ReadIndices.jar iterations index.file...");
        1
    }
}
