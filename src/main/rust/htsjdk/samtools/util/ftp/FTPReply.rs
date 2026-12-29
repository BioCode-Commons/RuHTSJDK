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
//! Read one FTP reply, consuming continuation lines through the first code
//! followed by an ASCII space. EOF before a terminating line has code -1.
#![allow(non_snake_case)]
use super::super::{HttpError, StringUtil};
use crate::htsjdk::samtools::util::java_trim;
use std::io::{BufRead, Read};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FTPReply {
    code: i32,
    reply: Option<String>,
}
impl FTPReply {
    pub fn new(reader: &mut (impl BufRead + ?Sized)) -> Result<Self, HttpError> {
        let mut buf = Vec::new();
        loop {
            buf.clear();
            // Bound the amount of storage used by a remote control line.
            let n = (&mut *reader).take(1_048_577).read_until(b'\n', &mut buf)?;
            if n == 0 {
                return Ok(Self {
                    code: -1,
                    reply: None,
                });
            }
            if n > 1_048_576 {
                return Err(HttpError::new(
                    "java.io.IOException",
                    "FTP reply line exceeds 1 MiB",
                ));
            }
            if buf.last() == Some(&b'\n') {
                buf.pop();
            }
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            let response = String::from_utf8_lossy(&buf);
            let mut chars = response.chars();
            let mut code = 0;
            let mut valid = true;
            for index in 0..4 {
                let c = chars.next().ok_or_else(|| {
                    HttpError::new(
                        "java.lang.StringIndexOutOfBoundsException",
                        format!("String index out of range: {index}"),
                    )
                })?;
                if index == 3 {
                    valid = c == ' ';
                    break;
                }
                match StringUtil::fromHexDigit(c) {
                    Ok(d @ 0..=9) => code = code * 10 + i32::from(d),
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                return Ok(Self {
                    code,
                    reply: Some(java_trim(chars.as_str()).to_owned()),
                });
            }
        }
    }
    pub fn getCode(&self) -> i32 {
        self.code
    }
    pub fn getReplyString(&self) -> Option<&str> {
        self.reply.as_deref()
    }
    pub fn isSuccess(&self) -> bool {
        self.isPositiveCompletion() || self.isPositiveIntermediate()
    }
    pub fn isPositiveCompletion(&self) -> bool {
        (200..300).contains(&self.code)
    }
    pub fn isPositiveIntermediate(&self) -> bool {
        (300..400).contains(&self.code)
    }
}
