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
        Self::withTransport(url, Arc::new(NativeHttpTransport))
    }
    pub fn withTransport(url: impl Into<String>, transport: Arc<dyn HttpTransport>) -> Self {
        // The original constructor clears the shared proxy for all helpers.
        Self::setProxy(None);
        Self {
            url: url.into(),
            transport,
        }
    }
    pub fn setProxy(proxy: Option<HttpProxy>) {
        *PROXY.write().unwrap_or_else(|e| e.into_inner()) = proxy;
    }
    fn request(
        &self,
        method: HttpMethod,
        range: Option<(i64, i64)>,
    ) -> Result<HttpResponse, HttpError> {
        let proxy = PROXY.read().unwrap_or_else(|e| e.into_inner()).clone();
        let mut request = HttpRequest::new(method, &self.url);
        request.range = range;
        request.proxy = proxy.as_ref();
        self.transport.execute(request)
    }
    pub fn getContentLengthTo(&self, mut output: impl Write) -> Result<i64, HttpError> {
        let response = self.request(HttpMethod::Head, None)?;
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
    }
}
impl URLHelper for HTTPHelper {
    fn getUrl(&self) -> &str {
        &self.url
    }
    fn getContentLength(&self) -> Result<i64, HttpError> {
        self.getContentLengthTo(io::stdout())
    }
    fn openInputStream(&self) -> Result<URLInputStream, HttpError> {
        let proxy = PROXY.read().unwrap_or_else(|e| e.into_inner()).clone();
        let mut request = HttpRequest::new(HttpMethod::Get, &self.url);
        request.proxy = proxy.as_ref();
        self.transport
            .executeForInputStream(request)
            .map(URLInputStream::fromBoxed)
    }
    fn openInputStreamForRange(&self, start: i64, end: i64) -> Result<URLInputStream, HttpError> {
        let response = self.request(HttpMethod::Get, Some((start, end)))?;
        if response.status != 206 {
            return Err(HttpError::statusError(
                response.status,
                format!(
                    "Error: range requested, expected response code 206 but found {}",
                    response.status
                ),
            ));
        }
        Ok(URLInputStream::fromBoxed(response.body))
    }
    fn exists(&self) -> Result<bool, HttpError> {
        Ok(self
            .request(HttpMethod::Head, None)
            .is_ok_and(|r| r.status == 200))
    }
}
