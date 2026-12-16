/*
 * Copyright (c) 2007-2011 by The Broad Institute of MIT and Harvard.  All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL),
 * Version 2.1 which is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR
 * WARRANTES OF ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING,
 * WITHOUT LIMITATION, WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
 * PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT OR OTHER DEFECTS, WHETHER
 * OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR RESPECTIVE
 * TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES
 * OF ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES,
 * ECONOMIC DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER
 * THE BROAD OR MIT SHALL BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT
 * SHALL KNOW OF THE POSSIBILITY OF THE FOREGOING.
 */

// Rust adaptation of HTSJDK 5.0.0, modified 2026-12-15.
//! Seekable FTP cursor. Single-byte reads are unsupported by the original
//! interface. Use readRange or Rust's Read implementation to read a block.
#![allow(non_snake_case)]
use super::super::util::{ftp::FTPEndpoint, HttpError};
use super::{
    seekable_stream::impl_seekable_io, SeekableFTPStreamHelper, SeekableStream, UserPasswordInput,
};
use std::io;
pub struct SeekableFTPStream {
    helper: SeekableFTPStreamHelper,
    mark: Option<i64>,
}
impl SeekableFTPStream {
    pub fn new(url: &str) -> Result<Self, HttpError> {
        Self::withUserPasswordInput(url, None)
    }
    pub fn withUserPasswordInput(
        url: &str,
        input: Option<Box<dyn UserPasswordInput + Send>>,
    ) -> Result<Self, HttpError> {
        Self::withEndpoint(url, input, FTPEndpoint::default())
    }
    pub fn withEndpoint(
        url: &str,
        input: Option<Box<dyn UserPasswordInput + Send>>,
        endpoint: FTPEndpoint,
    ) -> Result<Self, HttpError> {
        Ok(Self {
            helper: SeekableFTPStreamHelper::withEndpoint(url, input, endpoint)?,
            mark: None,
        })
    }
    /// Run the upstream example against a caller-supplied FTP URL.
    pub fn main(args: &[&str]) -> Result<(), HttpError> {
        let url = args.first().ok_or_else(|| {
            HttpError::new(
                "java.lang.IllegalArgumentException",
                "An FTP URL is required",
            )
        })?;
        let number = |i: usize, default: i64| {
            args.get(i).map_or(Ok(default), |s| {
                s.parse::<i64>().map_err(|_| {
                    HttpError::new(
                        "java.lang.NumberFormatException",
                        format!("For input string: \"{s}\""),
                    )
                })
            })
        };
        let start = number(1, 0x0b66c78)?;
        let len = i32::try_from(number(2, 8)?)
            .map_err(|_| HttpError::new("java.lang.NumberFormatException", "Invalid length"))?;
        let skip = number(3, 0x18)?;
        let mut stream = Self::new(url)?;
        let mut buf = vec![
            0;
            usize::try_from(len).map_err(|_| HttpError::new(
                "java.lang.NegativeArraySizeException",
                len.to_string()
            ))?
        ];
        stream.seek(start)?;
        for i in 1..=2 {
            if i == 2 {
                stream.skip(skip)?;
            }
            stream.readRange(&mut buf, 0, len)?;
            let expected = start
                .wrapping_add(i64::from(len) * i)
                .wrapping_add(if i == 2 { skip } else { 0 });
            if stream.position()? != expected && stream.position()? != stream.length()? {
                println!("{i}) updated position is incorrect");
            }
            println!("{i}) read:{}", String::from_utf8_lossy(&buf));
        }
        stream.close()?;
        Ok(())
    }
}
impl SeekableStream for SeekableFTPStream {
    fn getSource(&self) -> Option<&str> {
        None
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn seek(&mut self, n: i64) -> io::Result<()> {
        self.helper.seek(n);
        Ok(())
    }
    fn position(&self) -> io::Result<i64> {
        Ok(self.helper.position())
    }
    fn length(&self) -> io::Result<i64> {
        Ok(self.helper.length())
    }
    fn eof(&self) -> io::Result<bool> {
        Ok(self.helper.eof())
    }
    fn skip(&mut self, count: i64) -> io::Result<i64> {
        Ok(self.helper.skip(count))
    }
    fn read(&mut self) -> io::Result<i32> {
        self.helper.read().map_err(HttpError::intoIOError)
    }
    fn readNullable(&mut self, b: Option<&mut [u8]>, offset: i32, len: i32) -> io::Result<i32> {
        self.helper
            .readNullable(b, offset, len)
            .map_err(HttpError::intoIOError)
    }
    fn close(&mut self) -> io::Result<()> {
        self.helper.close();
        Ok(())
    }
}
impl_seekable_io!(SeekableFTPStream,);
