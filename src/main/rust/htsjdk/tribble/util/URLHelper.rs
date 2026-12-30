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
//! URL-bound metadata and caller-owned, closeable response streams.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::util::HttpError;
use std::io::{self, Read};

pub struct URLInputStream {
    body: Body,
}

enum Body {
    Plain(Option<Box<dyn Read + Send>>),
    Managed(Box<dyn ManagedBody>),
}

trait ManagedBody: Read + Send {
    fn close(&mut self) -> io::Result<()>;
}
struct StreamWithClose<R, F> {
    reader: R,
    close: F,
}
impl<R: Read, F> Read for StreamWithClose<R, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}
impl<R, F> ManagedBody for StreamWithClose<R, F>
where
    R: Read + Send,
    F: FnMut(&mut R) -> io::Result<()> + Send,
{
    fn close(&mut self) -> io::Result<()> {
        (self.close)(&mut self.reader)
    }
}

impl URLInputStream {
    pub fn new(input: impl Read + Send + 'static) -> Self {
        Self::fromBoxed(Box::new(input))
    }
    pub fn fromBoxed(input: Box<dyn Read + Send>) -> Self {
        Self {
            body: Body::Plain(Some(input)),
        }
    }
    /// A custom reader owns its close behavior. Each explicit call reaches
    /// the handler, including retries after an error and repeated closes.
    pub fn withClose<R, F>(reader: R, close: F) -> Self
    where
        R: Read + Send + 'static,
        F: FnMut(&mut R) -> io::Result<()> + Send + 'static,
    {
        Self {
            body: Body::Managed(Box::new(StreamWithClose { reader, close })),
        }
    }
    pub fn readByte(&mut self) -> io::Result<i32> {
        let mut byte = [0];
        match self.read(&mut byte)? {
            0 => Ok(-1),
            _ => Ok(i32::from(byte[0])),
        }
    }
    pub fn close(&mut self) -> io::Result<()> {
        match &mut self.body {
            Body::Plain(input) => {
                *input = None;
                Ok(())
            }
            Body::Managed(stream) => stream.close(),
        }
    }
}
impl Read for URLInputStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.body {
            Body::Plain(Some(input)) => input.read(buf),
            Body::Plain(None) => Err(io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed")),
            Body::Managed(stream) => stream.read(buf),
        }
    }
}

pub trait URLHelper: Send + Sync {
    fn getUrl(&self) -> &str;
    fn getContentLength(&self) -> Result<i64, HttpError>;
    fn openInputStream(&self) -> Result<URLInputStream, HttpError>;
    fn openInputStreamForRange(&self, start: i64, end: i64) -> Result<URLInputStream, HttpError>;
    fn exists(&self) -> Result<bool, HttpError>;
}
