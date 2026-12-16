/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! An HTTP byte-range cursor. Java's single-byte overload returns zero at
//! EOF, while readRange returns -1. Standard Read reports zero bytes at EOF.
#![allow(non_snake_case)]
use super::super::util::{
    FormatUtil, HttpError, HttpMethod, HttpProxy, HttpRequest, HttpTransport, HttpUtils,
    NativeHttpTransport,
};
use super::seekable_stream::impl_seekable_io;
use super::SeekableStream;
use std::{
    io::{self, Read},
    sync::Arc,
};

pub struct SeekableHTTPStream {
    url: String,
    transport: Arc<dyn HttpTransport>,
    proxy: Option<HttpProxy>,
    length: i64,
    position: i64,
    mark: Option<i64>,
}
impl SeekableHTTPStream {
    pub fn new(url: impl Into<String>) -> Self {
        Self::withProxy(url, None)
    }
    pub fn withProxy(url: impl Into<String>, proxy: Option<HttpProxy>) -> Self {
        Self::withTransport(url, proxy, Arc::new(NativeHttpTransport))
    }
    pub fn withTransport(
        url: impl Into<String>,
        proxy: Option<HttpProxy>,
        transport: Arc<dyn HttpTransport>,
    ) -> Self {
        let url = url.into();
        // The constructor uses HttpUtils for HEAD, independently of the
        // proxy supplied for subsequent ranged GET operations.
        let field =
            HttpUtils::getHeaderFieldWithTransport(&url, "Content-Length", transport.as_ref());
        let length = field.map_or(-1, |value| {
            FormatUtil::new().parseLong(&value).unwrap_or_else(|_| {
                eprintln!("WARNING: Invalid content length ({value}  for: {url}");
                -1
            })
        });
        Self {
            url,
            transport,
            proxy,
            length,
            position: 0,
            mark: None,
        }
    }
    fn range(&self, count: i32) -> Result<Box<dyn Read + Send>, HttpError> {
        let mut end = self.position.wrapping_add(i64::from(count)).wrapping_sub(1);
        // The inclusive upper bound is clamped to length, not length - 1.
        if self.length > 0 {
            end = end.min(self.length)
        }
        let mut request = HttpRequest::new(HttpMethod::Get, &self.url);
        request.range = Some((self.position, end));
        request.proxy = self.proxy.as_ref();
        // This overload accepts a full response from servers ignoring Range.
        self.transport.execute(request)?.intoInputStream(&self.url)
    }
}
impl SeekableStream for SeekableHTTPStream {
    fn getSource(&self) -> Option<&str> {
        Some(&self.url)
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn position(&self) -> io::Result<i64> {
        Ok(self.position)
    }
    fn length(&self) -> io::Result<i64> {
        Ok(self.length)
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.position = position;
        Ok(())
    }
    fn skip(&mut self, count: i64) -> io::Result<i64> {
        let skipped = count.min(self.length.wrapping_sub(self.position));
        self.position = self.position.wrapping_add(skipped);
        Ok(skipped)
    }
    fn eof(&self) -> io::Result<bool> {
        Ok(self.length > 0 && self.position >= self.length)
    }
    fn close(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn read(&mut self) -> io::Result<i32> {
        let mut byte = [0u8; 1];
        self.readRange(&mut byte, 0, 1)?;
        Ok(i32::from(byte[0]))
    }
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        len: i32,
    ) -> io::Result<i32> {
        let buffer = buffer.ok_or_else(|| {
            HttpError::new("java.lang.NullPointerException", "Null buffer").intoIOError()
        })?;
        let n = buffer.len();
        let target = buffer
            .get_mut(offset as usize..)
            .and_then(|rest| rest.get_mut(..len as usize))
            .ok_or_else(|| {
                HttpError::new(
                    "java.lang.IndexOutOfBoundsException",
                    format!("Offset={offset},len={len},buflen={n}"),
                )
                .intoIOError()
            })?;
        if len == 0 {
            return Ok(0);
        }
        if self.position == self.length {
            return Ok(-1);
        }
        let mut input = match self.range(len) {
            Ok(input) => input,
            Err(e)
                if e.status() == Some(416)
                    || e.className() == "java.io.EOFException"
                    || e.getMessage().contains("416") =>
            {
                return Ok(-1)
            }
            Err(e) => return Err(e.intoIOError()),
        };
        let mut count = 0;
        while count < target.len() {
            match input.read(&mut target[count..]) {
                Ok(0) => break,
                Ok(n) => count += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e)
                    if e.kind() == io::ErrorKind::UnexpectedEof
                        || e.to_string().contains("416") =>
                {
                    if count > 0 {
                        self.length = self.position.wrapping_add(count as i64)
                    }
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        if count == 0 {
            return Ok(-1);
        }
        self.position = self.position.wrapping_add(count as i64);
        Ok(count as i32)
    }
}
impl_seekable_io!(SeekableHTTPStream,);
