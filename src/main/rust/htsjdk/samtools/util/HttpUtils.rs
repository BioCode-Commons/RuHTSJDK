//! HTSJDK HTTP metadata and an injectable HTTP transport.
//!
//! The default implementation streams response bodies with ureq and Rustls.
//! Byte ranges refer to the original representation. The client requests
//! identity encoding and performs no transparent decompression. Proxy settings
//! are explicit. Redirects stay on the original scheme. The client owns
//! request framing and the destination host, matching HttpURLConnection's
//! default restrictions on caller-supplied headers. URL user-info is never
//! converted into an authorization header, including after a redirect.
#![allow(non_snake_case)]
use super::TupleElement;
use std::{
    fmt,
    io::{self, Read, Write},
    time::Duration,
};

#[derive(Debug)]
pub struct HttpError {
    class: &'static str,
    message: Option<String>,
    status: Option<u16>,
    cause: Option<Box<dyn std::error::Error + Send + Sync>>,
}
impl HttpError {
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            message: Some(message.into()),
            ..Self::withoutMessage(class)
        }
    }
    /// A Java exception constructed without a detail message.
    pub fn withoutMessage(class: &'static str) -> Self {
        Self {
            class,
            message: None,
            status: None,
            cause: None,
        }
    }
    pub(crate) fn statusError(status: u16, message: impl Into<String>) -> Self {
        Self {
            status: Some(status),
            ..Self::new("java.io.IOException", message)
        }
    }
    pub fn status(&self) -> Option<u16> {
        self.status
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    /// Preserve the existing text API for callers that treat null as empty.
    pub fn getMessage(&self) -> &str {
        self.getMessageOrNull().unwrap_or_default()
    }
    /// Distinguish a missing exception message from an explicit empty string.
    pub fn getMessageOrNull(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn intoIOError(self) -> io::Error {
        let kind = match self.class {
            "java.io.FileNotFoundException" => io::ErrorKind::NotFound,
            "java.io.EOFException" => io::ErrorKind::UnexpectedEof,
            "java.net.SocketTimeoutException" => io::ErrorKind::TimedOut,
            "java.lang.IndexOutOfBoundsException"
            | "java.lang.NullPointerException"
            | "java.lang.IllegalArgumentException" => io::ErrorKind::InvalidInput,
            _ => io::ErrorKind::Other,
        };
        io::Error::new(kind, self)
    }
    fn transport(error: ureq::Transport) -> Self {
        let class = match error.kind() {
            ureq::ErrorKind::Dns => "java.net.UnknownHostException",
            ureq::ErrorKind::ConnectionFailed => "java.net.ConnectException",
            ureq::ErrorKind::InvalidUrl | ureq::ErrorKind::UnknownScheme => {
                "java.net.MalformedURLException"
            }
            ureq::ErrorKind::TooManyRedirects => "java.net.ProtocolException",
            _ => "java.io.IOException",
        };
        let msg = error
            .message()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{:?}", error.kind()));
        Self {
            cause: Some(Box::new(error)),
            ..Self::new(class, msg)
        }
    }
}
impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
impl std::error::Error for HttpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_deref().map(|e| e as &dyn std::error::Error)
    }
}
impl From<io::Error> for HttpError {
    fn from(e: io::Error) -> Self {
        let class = match e.kind() {
            io::ErrorKind::UnexpectedEof => "java.io.EOFException",
            io::ErrorKind::TimedOut => "java.net.SocketTimeoutException",
            _ => "java.io.IOException",
        };
        Self {
            class,
            message: Some(e.to_string()),
            status: None,
            cause: Some(Box::new(e)),
        }
    }
}
type Result<T> = std::result::Result<T, HttpError>;

/// Explicit HTTP proxy. Its debug representation omits addresses and credentials.
#[derive(Clone)]
pub struct HttpProxy(ureq::Proxy);
impl HttpProxy {
    pub fn new(address: &str) -> Result<Self> {
        ureq::Proxy::new(address)
            .map(Self)
            .map_err(|_| HttpError::new("java.lang.IllegalArgumentException", "Invalid HTTP proxy"))
    }
}
impl fmt::Debug for HttpProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HttpProxy(..)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Head,
    Post,
}
impl HttpMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
        }
    }
}
/// Requests support custom headers and one inclusive byte range.
/// Only POST accepts a body. It is borrowed for the duration of execute().
#[derive(Clone)]
pub struct HttpRequest<'a> {
    pub method: HttpMethod,
    pub url: &'a str,
    pub range: Option<(i64, i64)>,
    pub proxy: Option<&'a HttpProxy>,
    pub read_timeout: Option<Duration>,
    pub headers: Vec<(String, String)>,
    pub body: Option<&'a [u8]>,
}
impl<'a> HttpRequest<'a> {
    pub fn new(method: HttpMethod, url: &'a str) -> Self {
        Self {
            method,
            url,
            range: None,
            proxy: None,
            read_timeout: None,
            headers: Vec::new(),
            body: None,
        }
    }
}

/// Response metadata and a streaming body. The transport returns a response
/// for non-success statuses so the caller can apply method-specific rules.
pub struct HttpResponse {
    pub status: u16,
    pub reason: String,
    pub version: String,
    pub headers: Vec<(String, String)>,
    pub body: Box<dyn Read + Send>,
}
impl HttpResponse {
    pub fn new(
        status: u16,
        reason: impl Into<String>,
        headers: Vec<(String, String)>,
        body: impl Read + Send + 'static,
    ) -> Self {
        Self {
            status,
            reason: reason.into(),
            version: "HTTP/1.1".into(),
            headers,
            body: Box::new(body),
        }
    }
    pub fn getHeaderField(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    pub(crate) fn statusLine(&self) -> String {
        if self.reason.is_empty() {
            format!("{} {}", self.version, self.status)
        } else {
            format!("{} {} {}", self.version, self.status, self.reason)
        }
    }
    pub(crate) fn intoInputStream(self, url: &str) -> Result<Box<dyn Read + Send>> {
        if self.status < 400 {
            return Ok(self.body);
        }
        if self.status == 404 || self.status == 410 {
            return Err(HttpError {
                status: Some(self.status),
                ..HttpError::new("java.io.FileNotFoundException", url)
            });
        }
        Err(HttpError::statusError(
            self.status,
            format!(
                "Server returned HTTP response code: {} for URL: {url}",
                self.status
            ),
        ))
    }
}
pub trait HttpTransport: Send + Sync {
    fn execute(&self, request: HttpRequest<'_>) -> Result<HttpResponse>;

    /// Open a legacy URL response as an input stream. A transport that
    /// follows redirects can override this method to report the final URL
    /// when a response status does not provide a readable stream.
    fn executeForInputStream(&self, request: HttpRequest<'_>) -> Result<Box<dyn Read + Send>> {
        let url = request.url;
        self.execute(request)?.intoInputStream(url)
    }
}
impl<F> HttpTransport for F
where
    F: for<'a> Fn(HttpRequest<'a>) -> Result<HttpResponse> + Send + Sync,
{
    fn execute(&self, request: HttpRequest<'_>) -> Result<HttpResponse> {
        self(request)
    }
}

// Apply the JDK client's default request header restrictions, including
// the exception for Connection: close. The native transport fills in the
// destination host and computes the length from the actual body.
fn restricted_header(name: &str, value: &str) -> bool {
    let key = name.to_ascii_lowercase();
    match key.as_str() {
        "connection" => !value.eq_ignore_ascii_case("close"),
        "access-control-request-headers"
        | "access-control-request-method"
        | "content-length"
        | "content-transfer-encoding"
        | "host"
        | "keep-alive"
        | "origin"
        | "trailer"
        | "transfer-encoding"
        | "upgrade"
        | "via" => true,
        _ => key.starts_with("sec-"),
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeHttpTransport;
impl HttpTransport for NativeHttpTransport {
    fn execute(&self, request: HttpRequest<'_>) -> Result<HttpResponse> {
        Self::send(request).map(|(response, _)| response)
    }
    fn executeForInputStream(&self, request: HttpRequest<'_>) -> Result<Box<dyn Read + Send>> {
        let (response, effective_url) = Self::send(request)?;
        response.intoInputStream(&effective_url)
    }
}
// Only legacy URLConnection readers use this adapter. Explicit transports,
// filesystem providers and normal NativeHttpTransport requests stay strict.
struct LegacyUrlTransport;
struct LegacyUrlBody(Box<dyn Read + Send>);
impl Read for LegacyUrlBody {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // An empty read with bytes outstanding trips ureq's short-body check.
        if buf.is_empty() {
            return Ok(0);
        }
        match self.0.read(buf) {
            // HttpURLConnection returns EOF on a clean close before the
            // advertised length. Only ureq 2.12.1's fixed-length reader
            // emits this diagnostic. Preserve framing, TLS and socket errors.
            Err(e)
                if e.kind() == io::ErrorKind::UnexpectedEof
                    && e.to_string() == "response body closed before all bytes were read" =>
            {
                Ok(0)
            }
            other => other,
        }
    }
}
impl LegacyUrlTransport {
    fn send(request: HttpRequest<'_>) -> Result<(HttpResponse, String)> {
        let read_body = request.method == HttpMethod::Get;
        let (mut response, url) = NativeHttpTransport::send(request)?;
        if read_body && response.status < 400 {
            response.body = Box::new(LegacyUrlBody(response.body));
        }
        Ok((response, url))
    }
}
impl HttpTransport for LegacyUrlTransport {
    fn execute(&self, request: HttpRequest<'_>) -> Result<HttpResponse> {
        Self::send(request).map(|(response, _)| response)
    }
    fn executeForInputStream(&self, request: HttpRequest<'_>) -> Result<Box<dyn Read + Send>> {
        let (response, url) = Self::send(request)?;
        response.intoInputStream(&url)
    }
}
impl NativeHttpTransport {
    pub(crate) fn forUrlConnection() -> impl HttpTransport {
        LegacyUrlTransport
    }

    fn send(request: HttpRequest<'_>) -> Result<(HttpResponse, String)> {
        let mut builder = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0);
        if let Some(timeout) = request.read_timeout {
            builder = builder.timeout_read(timeout);
        }
        if let Some(proxy) = request.proxy {
            builder = builder.proxy(proxy.0.clone());
        }
        let agent = builder.build();
        if request.method != HttpMethod::Post && request.body.is_some() {
            return Err(HttpError::new(
                "java.lang.IllegalArgumentException",
                "Only POST accepts a request body",
            ));
        }
        let mut method = request.method;
        let mut url = request.url.to_owned();
        let mut forward_headers = true;
        let mut forward_range = true;
        for _ in 0..20 {
            let mut query = agent.request(method.as_str(), &url);
            let current = query.request_url().map_err(|_| {
                HttpError::new("java.net.MalformedURLException", "Invalid HTTP URL")
            })?;
            if !matches!(current.scheme(), "http" | "https") {
                return Err(HttpError::new(
                    "java.net.MalformedURLException",
                    "Expected an HTTP or HTTPS URL",
                ));
            }
            // ureq synthesizes Basic authentication from URL user-info.
            // HttpURLConnection uses explicit request headers instead.
            let parsed = current.as_url();
            if !parsed.username().is_empty() || parsed.password().is_some() {
                let mut destination = parsed.clone();
                destination
                    .set_password(None)
                    .and_then(|()| destination.set_username(""))
                    .map_err(|()| {
                        HttpError::new("java.net.MalformedURLException", "Invalid HTTP URL")
                    })?;
                query = agent.request_url(method.as_str(), &destination);
            }
            for (name, value) in &request.headers {
                // A redirected htsget block can move to a storage host.
                // Its public byte range remains necessary, but arbitrary
                // caller headers must not cross origins.
                if !(forward_headers || forward_range && name.eq_ignore_ascii_case("Range")) {
                    continue;
                }
                if name.is_empty()
                    || name
                        .bytes()
                        .any(|c| !(c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c)))
                    || value.contains(['\n', '\r', '\0'])
                {
                    return Err(HttpError::new(
                        "java.lang.IllegalArgumentException",
                        "Invalid HTTP header",
                    ));
                }
                if !(restricted_header(name, value)
                    || request.range.is_some() && name.eq_ignore_ascii_case("Range"))
                {
                    query = query.set(name, value);
                }
            }
            if query.header("Accept-Encoding").is_none() {
                query = query.set("Accept-Encoding", "identity");
            }
            if method == HttpMethod::Post && query.header("Content-Type").is_none() {
                query = query.set("Content-Type", "application/x-www-form-urlencoded");
            }
            if let Some((start, end)) = request.range.filter(|_| forward_range) {
                query = query.set("Range", &format!("bytes={start}-{end}"));
            }
            let result = if method == HttpMethod::Post {
                query.send_bytes(request.body.unwrap_or_default())
            } else {
                query.call()
            };
            let response = match result {
                Ok(value) | Err(ureq::Error::Status(_, value)) => value,
                Err(ureq::Error::Transport(e)) => return Err(HttpError::transport(e)),
            };
            // ureq exposes lowercase names. Keep wire order and repeated
            // values so getHeaderField returns the final occurrence.
            let mut headers = Vec::new();
            for name in response.headers_names() {
                if headers.iter().any(|(k, _): &(String, String)| k == &name) {
                    continue;
                }
                headers.extend(
                    response
                        .all(&name)
                        .into_iter()
                        .map(|v| (name.clone(), v.to_owned())),
                );
            }
            let response = HttpResponse {
                status: response.status(),
                reason: response.status_text().into(),
                version: response.http_version().into(),
                headers,
                body: response.into_reader(),
            };
            let status = response.status;
            if matches!(status, 300 | 301 | 302 | 303 | 307) {
                if let Some(location) = response.getHeaderField("Location") {
                    if let Ok(next) = current.as_url().join(location) {
                        if next.scheme() == current.scheme() {
                            let same_origin = current.as_url().origin() == next.origin();
                            if method == HttpMethod::Post {
                                if status != 307 {
                                    // HttpURLConnection changes POST to a fresh GET.
                                    method = HttpMethod::Get;
                                    forward_headers = false;
                                    forward_range = false;
                                } else if !same_origin {
                                    return Err(HttpError::new(
                                        "java.net.ProtocolException",
                                        "Refusing to forward a POST body to another origin",
                                    ));
                                }
                            }
                            forward_headers &= same_origin;
                            url = next.to_string();
                            continue;
                        }
                    }
                }
            }
            return Ok((response, url));
        }
        Err(HttpError::new(
            "java.net.ProtocolException",
            "Server redirected too many  times (20)",
        ))
    }
}

pub struct HttpUtils;
impl HttpUtils {
    // The Broad HTTP NIO provider delays after each failed attempt, even
    // the final one. Measure the sleep itself and exclude request time.
    // The optional filesystem retries reads independently of ordinary
    // HttpURLConnection requests. Only the HTTP client retries a disconnect
    // before response headers, once within each filesystem attempt.

    pub fn getETag(url: &str) -> Option<String> {
        Self::getHeaderField(url, "ETag")
    }
    pub fn getHeaderField(url: &str, name: &str) -> Option<String> {
        Self::getHeaderFieldWithTransport(url, name, &NativeHttpTransport)
    }
    pub(crate) fn getHeaderFieldWithTransport(
        url: &str,
        name: &str,
        transport: &dyn HttpTransport,
    ) -> Option<String> {
        let mut request = HttpRequest::new(HttpMethod::Head, url);
        request.read_timeout = Some(Duration::from_millis(3000));
        let response = transport.execute(request).ok()?;
        response.getHeaderField(name).map(str::to_owned)
    }
    pub fn resourceAvailable(url: &str) -> bool {
        Self::getETag(url).is_some()
    }
    pub fn printHeaderFields(url: &str) {
        let run = || -> Result<()> {
            let mut output = io::stdout().lock();
            let mut request = HttpRequest::new(HttpMethod::Get, url);
            request.read_timeout = Some(Duration::from_millis(3000));
            let response = NativeHttpTransport.execute(request)?;
            // The status line is the null key. HttpURLConnection visits fields
            // in reverse order when inserting them into its header map.
            let mut keys = Vec::new();
            for (name, _) in response.headers.iter().rev() {
                if !keys.contains(&Some(name.as_str())) {
                    keys.push(Some(name.as_str()));
                }
            }
            keys.push(None);
            let mut size = 16;
            while keys.len() > size * 3 / 4 {
                size *= 2
            }
            keys.sort_by_key(|k| {
                let h = k.javaHashCode() as u32;
                (h ^ (h >> 16)) as usize & (size - 1)
            });
            for key in keys {
                if let Some(name) = key {
                    writeln!(
                        output,
                        "{name}\t{}",
                        response.getHeaderField(name).unwrap_or("null")
                    )?;
                } else {
                    writeln!(output, "null\t{}", response.statusLine())?;
                }
            }
            Ok(())
        };
        if let Err(error) = run() {
            eprintln!("{}: {error}", error.className());
        }
    }
    /// Run the example against an explicitly supplied URL.
    pub fn main(args: &[&str]) -> Result<()> {
        let url = args.first().ok_or_else(|| {
            HttpError::new(
                "java.lang.IllegalArgumentException",
                "An HTTP or HTTPS URL is required",
            )
        })?;
        println!("{}", Self::getETag(url).as_deref().unwrap_or("null"));
        println!("{}", Self::resourceAvailable(url));
        Ok(())
    }
}
