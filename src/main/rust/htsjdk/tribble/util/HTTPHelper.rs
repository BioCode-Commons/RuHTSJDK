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
//! HTTP metadata, full response streams and strict 206 range requests.
#![allow(non_snake_case)]
use super::{URLHelper, URLInputStream};
use crate::htsjdk::samtools::util::{
    FormatUtil, HttpError, HttpMethod, HttpProxy, HttpRequest, HttpResponse, HttpTransport,
    NativeHttpTransport,
};
use std::{
    io::{self, Write},
    sync::{Arc, RwLock},
};

static PROXY: RwLock<Option<HttpProxy>> = RwLock::new(None);

pub struct HTTPHelper {
    url: String,
    transport: Arc<dyn HttpTransport>,
}
impl HTTPHelper {
    pub fn new(url: impl Into<String>) -> Self {
        Self::withTransport(url, Arc::new(NativeHttpTransport::forUrlConnection()))
    }
    pub fn withTransport(url: impl Into<String>, transport: Arc<dyn HttpTransport>) -> Self {
        // The original constructor clears the shared proxy for all helpers.
        // The native transport has no URLConnection cache to disable.
        Self::setProxy(None);
        Self {
            url: url.into(),
            transport,
        }
    }
    pub fn setProxy(proxy: Option<HttpProxy>) {
        *PROXY.write().unwrap_or_else(|e| e.into_inner()) = proxy;
    }
    fn head<T>(
        &self,
        inspect: impl FnOnce(&HttpResponse) -> Result<T, HttpError>,
    ) -> Result<T, HttpError> {
        let proxy = PROXY.read().unwrap_or_else(|e| e.into_inner()).clone();
        let mut request = HttpRequest::new(HttpMethod::Head, &self.url);
        request.proxy = proxy.as_ref();
        let response = self.transport.execute(request)?;
        inspect(&response)
    }
    pub fn getContentLengthTo(&self, mut output: impl Write) -> Result<i64, HttpError> {
        self.head(|response| {
            if response.status != 200 {
                writeln!(
                    output,
                    "Error ({} ) fetching content length: {}",
                    response.reason, self.url
                )?;
                return Ok(-1);
            }
            match response.getHeaderField("Content-Length") {
                None => Ok(-1),
                Some(value) => FormatUtil::new()
                    .parseLong(value)
                    .map_err(|message| HttpError::new("java.lang.NumberFormatException", message)),
            }
        })
    }
    fn stream(&self, range: Option<(i64, i64)>) -> Result<URLInputStream, HttpError> {
        let proxy = PROXY.read().unwrap_or_else(|e| e.into_inner()).clone();
        let mut request = HttpRequest::new(HttpMethod::Get, &self.url);
        request.proxy = proxy.as_ref();
        request.range = range;
        if range.is_none() {
            return self
                .transport
                .executeForInputStream(request)
                .map(URLInputStream::fromBoxed);
        }
        let response = self.transport.execute(request)?;
        if response.status != 206 {
            return Err(range_error(response.status));
        }
        Ok(URLInputStream::fromBoxed(response.body))
    }
}

fn range_error(status: u16) -> HttpError {
    HttpError::statusError(
        status,
        format!("Error: range requested, expected response code 206 but found {status}"),
    )
}

impl URLHelper for HTTPHelper {
    fn getUrl(&self) -> &str {
        &self.url
    }
    fn getContentLength(&self) -> Result<i64, HttpError> {
        self.getContentLengthTo(io::stdout())
    }
    fn openInputStream(&self) -> Result<URLInputStream, HttpError> {
        self.stream(None)
    }
    fn openInputStreamForRange(&self, start: i64, end: i64) -> Result<URLInputStream, HttpError> {
        self.stream(Some((start, end)))
    }
    fn exists(&self) -> Result<bool, HttpError> {
        Ok(self
            .head(|response| Ok(response.status))
            .is_ok_and(|s| s == 200))
    }
}
