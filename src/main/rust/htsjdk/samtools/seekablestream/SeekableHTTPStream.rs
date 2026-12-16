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

// The optional GATK NIO provider has different semantics from the legacy
// SeekableHTTPStream above. It keeps the GET body open, caches a successful
// HEAD length, and reopens the original URL on non-local seeks.
struct ProviderChannel {
    url: String,
    transport: Arc<dyn HttpTransport>,
    input: Option<Box<dyn Read + Send>>,
    length: std::sync::OnceLock<i64>,
    position: i64,
    mark: Option<i64>,
}

impl SeekableHTTPStream {
    pub(crate) fn openProviderInput(
        url: &str,
        transport: &dyn HttpTransport,
    ) -> io::Result<Box<dyn Read + Send>> {
        ProviderChannel::get(url, transport, 0)
    }

    pub(crate) fn openProvider(
        url: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> io::Result<Box<dyn SeekableStream + Send>> {
        let input = Self::openProviderInput(url, transport.as_ref())?;
        Ok(Box::new(ProviderChannel {
            url: url.to_owned(),
            transport,
            input: Some(input),
            length: std::sync::OnceLock::new(),
            position: 0,
            mark: None,
        }))
    }
}

impl ProviderChannel {
    fn get(
        url: &str,
        transport: &dyn HttpTransport,
        start: i64,
    ) -> io::Result<Box<dyn Read + Send>> {
        let mut request = HttpRequest::new(HttpMethod::Get, url);
        if start != 0 {
            request
                .headers
                .push(("Range".into(), format!("bytes={start}-")));
        }
        let response = transport
            .executeForPath(request)
            .map_err(HttpError::intoIOError)?;
        match response.status {
            200 if start != 0 => Err(HttpError::new(
                "org.broadinstitute.http.nio.IncompatibleResponseToRangeQueryException",
                format!("Server returned entire file instead of subrange for {url}"),
            )
            .intoIOError()),
            200 | 206 => Ok(response.body),
            404 => Err(HttpError::new("java.io.FileNotFoundException", url).intoIOError()),
            status => Err(HttpError::new(
                "org.broadinstitute.http.nio.UnexpectedHttpResponseException",
                format!("Unexpected http response code: {status} when requesting {url}"),
            )
            .intoIOError()),
        }
    }

    fn closed() -> io::Error {
        HttpError::new("java.nio.channels.ClosedChannelException", "").intoIOError()
    }
}

impl SeekableStream for ProviderChannel {
    fn length(&self) -> io::Result<i64> {
        if self.input.is_none() {
            return Ok(0);
        }
        if let Some(length) = self.length.get() {
            return Ok(*length);
        }
        let request = HttpRequest::new(HttpMethod::Head, &self.url);
        // SeekablePathStream.length returns zero on an I/O failure. A failed
        // size lookup does not poison subsequent attempts to obtain the length.
        if let Ok(response) = self.transport.executeForPath(request) {
            if response.status == 200 {
                if let Some(length) = response
                    .getHeaderField("Content-Length")
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|&n| n >= 0)
                {
                    let _ = self.length.set(length);
                    return Ok(length);
                }
            }
        }
        Ok(0)
    }
    fn position(&self) -> io::Result<i64> {
        self.input
            .as_ref()
            .map(|_| self.position)
            .ok_or_else(Self::closed)
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        let current = self.position()?;
        if position < 0 {
            return Err(HttpError::new(
                "java.lang.IllegalArgumentException",
                format!("Cannot seek to a negative position (from {current} to {position} )."),
            )
            .intoIOError());
        }
        let gap = position - current;
        if gap == 0 {
            return Ok(());
        }
        if (1..8192).contains(&gap) {
            let reader = self.input.as_mut().ok_or_else(Self::closed)?;
            let skipped = io::copy(&mut reader.take(gap as u64), &mut io::sink())?;
            self.position += skipped as i64;
            if self.position == position {
                return Ok(());
            }
        }
        let replacement = Self::get(&self.url, self.transport.as_ref(), position)?;
        self.input = Some(replacement);
        self.position = position;
        Ok(())
    }
    fn skip(&mut self, count: i64) -> io::Result<i64> {
        let current = self.position()?;
        self.seek(current.wrapping_add(count))?;
        Ok(self.position.wrapping_sub(current))
    }
    fn close(&mut self) -> io::Result<()> {
        self.input = None;
        Ok(())
    }
    fn eof(&self) -> io::Result<bool> {
        Ok(self.length()? == self.position()?)
    }
    fn getSource(&self) -> Option<&str> {
        Some(&self.url)
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        length: i32,
    ) -> io::Result<i32> {
        let dest = super::seekable_stream::range(buffer, offset, length)?;
        if dest.is_empty() {
            return Ok(0);
        }
        let input = self.input.as_mut().ok_or_else(Self::closed)?;
        let n = super::seekable_stream::read_file(input, dest, true)?;
        if n > 0 {
            self.position = self.position.wrapping_add(i64::from(n));
        }
        Ok(n)
    }
}
