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
/// Operations used by HTTPHelper when a caller supplies a URL connection
/// handler. Opening the connection object does not send an HTTP request.
pub trait HTTPConnection: Send {
    fn setDefaultUseCaches(&mut self, enabled: bool);
    fn setRequestMethod(&mut self, method: HttpMethod) -> Result<(), HttpError>;
    fn setRequestProperty(&mut self, name: &str, value: &str);
    fn getResponseCode(&mut self) -> Result<u16, HttpError>;
    fn getResponseMessage(&mut self) -> Result<String, HttpError>;
    fn getHeaderField(&mut self, name: &str) -> Option<String>;
    fn getInputStream(&mut self) -> Result<URLInputStream, HttpError>;
    fn disconnect(&mut self);
}

type Factory =
    dyn Fn(&str, Option<&HttpProxy>) -> Result<Box<dyn HTTPConnection>, HttpError> + Send + Sync;
enum Backend {
    Transport(Arc<dyn HttpTransport>),
    Custom(Box<Factory>),
}
enum Connection<'a> {
    Transport(&'a dyn HttpTransport, Option<HttpProxy>),
    Custom(Box<dyn HTTPConnection>),
}

// HEAD disconnects on all exit paths. A GET hands the connection to
// the caller's stream and disconnects only after its body closes.
struct Head(Box<dyn HTTPConnection>);
impl Drop for Head {
    fn drop(&mut self) {
        self.0.disconnect();
    }
}

struct WrapperInputStream {
    connection: Box<dyn HTTPConnection>,
    input: URLInputStream,
}
impl WrapperInputStream {
    fn wrap(mut connection: Box<dyn HTTPConnection>) -> Result<URLInputStream, HttpError> {
        let input = connection.getInputStream()?;
        Ok(URLInputStream::withClose(
            Self { connection, input },
            Self::close,
        ))
    }
    fn close(&mut self) -> io::Result<()> {
        self.input.close()?;
        self.connection.disconnect();
        Ok(())
    }
}
impl io::Read for WrapperInputStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.input.read(buf)
    }
}

pub struct HTTPHelper {
    url: String,
    backend: Backend,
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
            backend: Backend::Transport(transport),
        }
    }
    /// Model a URLStreamHandler, including the constructor's separate,
    /// unconnected object and the independently closeable response body.
    pub fn withConnectionFactory<F>(url: impl Into<String>, factory: F) -> Self
    where
        F: Fn(&str, Option<&HttpProxy>) -> Result<Box<dyn HTTPConnection>, HttpError>
            + Send
            + Sync
            + 'static,
    {
        Self::setProxy(None);
        let helper = Self {
            url: url.into(),
            backend: Backend::Custom(Box::new(factory)),
        };
        // Java logs an IOException here and retries on the next operation.
        if let Ok(Connection::Custom(mut connection)) = helper.openConnection() {
            connection.setDefaultUseCaches(false);
        }
        helper
    }
    pub fn setProxy(proxy: Option<HttpProxy>) {
        *PROXY.write().unwrap_or_else(|e| e.into_inner()) = proxy;
    }
    fn openConnection(&self) -> Result<Connection<'_>, HttpError> {
        let proxy = PROXY.read().unwrap_or_else(|e| e.into_inner()).clone();
        match &self.backend {
            Backend::Transport(t) => Ok(Connection::Transport(t.as_ref(), proxy)),
            Backend::Custom(factory) => factory(&self.url, proxy.as_ref()).map(Connection::Custom),
        }
    }
    fn head<T>(
        &self,
        inspect: impl FnOnce(HeadResponse<'_>) -> Result<T, HttpError>,
    ) -> Result<T, HttpError> {
        match self.openConnection()? {
            Connection::Transport(t, proxy) => {
                let mut request = HttpRequest::new(HttpMethod::Head, &self.url);
                request.proxy = proxy.as_ref();
                let response = t.execute(request)?;
                inspect(HeadResponse::Transport(&response))
            }
            Connection::Custom(connection) => {
                let mut head = Head(connection);
                head.0.setRequestMethod(HttpMethod::Head)?;
                inspect(HeadResponse::Custom(head.0.as_mut()))
            }
        }
    }
    pub fn getContentLengthTo(&self, mut output: impl Write) -> Result<i64, HttpError> {
        self.head(|mut response| {
            if response.status()? != 200 {
                writeln!(
                    output,
                    "Error ({} ) fetching content length: {}",
                    response.reason()?,
                    self.url
                )?;
                return Ok(-1);
            }
            let custom;
            let value = match response {
                HeadResponse::Transport(r) => r.getHeaderField("Content-Length"),
                HeadResponse::Custom(c) => {
                    custom = c.getHeaderField("Content-Length");
                    custom.as_deref()
                }
            };
            match value {
                None => Ok(-1),
                Some(value) => FormatUtil::new()
                    .parseLong(value)
                    .map_err(|message| HttpError::new("java.lang.NumberFormatException", message)),
            }
        })
    }
    fn stream(&self, range: Option<(i64, i64)>) -> Result<URLInputStream, HttpError> {
        match self.openConnection()? {
            Connection::Transport(t, proxy) => {
                let mut request = HttpRequest::new(HttpMethod::Get, &self.url);
                request.proxy = proxy.as_ref();
                request.range = range;
                if range.is_none() {
                    return t
                        .executeForInputStream(request)
                        .map(URLInputStream::fromBoxed);
                }
                let response = t.execute(request)?;
                if response.status != 206 {
                    return Err(range_error(response.status));
                }
                Ok(URLInputStream::fromBoxed(response.body))
            }
            Connection::Custom(mut connection) => {
                if let Some((start, end)) = range {
                    connection.setRequestProperty("Range", &format!("bytes={start}-{end}"));
                    if connection.getResponseCode()? != 206 {
                        // The original calls the accessor again for the diagnostic.
                        return Err(range_error(connection.getResponseCode()?));
                    }
                }
                WrapperInputStream::wrap(connection)
            }
        }
    }
}

fn range_error(status: u16) -> HttpError {
    HttpError::statusError(
        status,
        format!("Error: range requested, expected response code 206 but found {status}"),
    )
}

enum HeadResponse<'a> {
    Transport(&'a HttpResponse),
    Custom(&'a mut dyn HTTPConnection),
}
impl HeadResponse<'_> {
    fn status(&mut self) -> Result<u16, HttpError> {
        match self {
            Self::Transport(r) => Ok(r.status),
            Self::Custom(c) => c.getResponseCode(),
        }
    }
    fn reason(&mut self) -> Result<String, HttpError> {
        match self {
            Self::Transport(r) => Ok(r.reason.clone()),
            Self::Custom(c) => c.getResponseMessage(),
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
        self.stream(None)
    }
    fn openInputStreamForRange(&self, start: i64, end: i64) -> Result<URLInputStream, HttpError> {
        self.stream(Some((start, end)))
    }
    fn exists(&self) -> Result<bool, HttpError> {
        Ok(self
            .head(|mut response| response.status())
            .is_ok_and(|s| s == 200))
    }
}
