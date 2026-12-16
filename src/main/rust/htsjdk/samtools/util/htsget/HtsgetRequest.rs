//! htsget GET request construction and response handling.
//!
//! Construction and URI rendering are local. Request execution can use
//! the native HTTP client or a caller-supplied transport.
//! Locatable values are captured as coordinate snapshots. URI reconstruction
//! preserves decoded query components and Java's fixed parameter ordering.
#![allow(non_snake_case)]
use super::super::{
    FileExtensions as Ext, HttpMethod, HttpRequest, HttpTransport, Interval, Locatable, Log,
    NativeHttpTransport, RuntimeIOException,
};
use super::{
    htsget_response::check_uri, HtsgetClass, HtsgetErrorResponse, HtsgetFormat, HtsgetRequestField,
    HtsgetResponse, HtsgetResponseError,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
    io::{self, Read},
    sync::LazyLock,
};
pub(super) type Result<T> = std::result::Result<T, HtsgetRequestError>;
static UNMAPPED: LazyLock<Interval> = LazyLock::new(|| Interval::new("*", 1, i32::MAX));

#[derive(Debug)]
pub enum HtsgetRequestError {
    Invalid(String),
    IllegalState(String),
    Io(RuntimeIOException),
    Response(HtsgetResponseError),
}
impl HtsgetRequestError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "java.lang.IllegalArgumentException",
            Self::IllegalState(_) => "java.lang.IllegalStateException",
            Self::Io(e) => e.getClassName(),
            Self::Response(e) => e.className(),
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Invalid(s) | Self::IllegalState(s) => Some(s.clone()),
            Self::Io(e) => e.getMessage().map(str::to_owned),
            Self::Response(e) => e.getMessage(),
        }
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.source()
    }
}
impl Error for HtsgetRequestError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(e) => e.getCause(),
            Self::Response(e) => e.getCause(),
            _ => None,
        }
    }
}
impl fmt::Display for HtsgetRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            self.getMessage()
                .as_deref()
                .unwrap_or_else(|| self.className()),
        )
    }
}
impl From<HtsgetResponseError> for HtsgetRequestError {
    fn from(e: HtsgetResponseError) -> Self {
        Self::Response(e)
    }
}

/// Request bytes before any HTTP-specific defaults are applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HtsgetHttpRequest {
    pub method: &'static str,
    pub uri: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Vec<u8>>,
}

pub struct HtsgetHttpResponse {
    pub status: i32,
    pub content_type: Option<String>,
    pub input: Box<dyn Read>,
}
impl HtsgetHttpResponse {
    pub fn new(status: i32, content_type: Option<&str>, input: impl Read + 'static) -> Self {
        Self {
            status,
            content_type: content_type.map(str::to_owned),
            input: Box::new(input),
        }
    }
}

/// A connection failure and an input stream failure have distinct HTSJDK
/// diagnostics. Return the latter via the response reader.
pub trait HtsgetTransport {
    fn connect(&mut self, request: &HtsgetHttpRequest) -> io::Result<HtsgetHttpResponse>;
}
impl<F: FnMut(&HtsgetHttpRequest) -> io::Result<HtsgetHttpResponse>> HtsgetTransport for F {
    fn connect(&mut self, request: &HtsgetHttpRequest) -> io::Result<HtsgetHttpResponse> {
        self(request)
    }
}
impl HtsgetHttpRequest {
    pub(super) fn build(uri: String, body: Option<Vec<u8>>) -> Self {
        let mut headers =
            BTreeMap::from([("Accept".into(), HtsgetRequest::ACCEPT_TYPE.to_owned())]);
        let method = if let Some(data) = &body {
            headers.insert("Content-Length".into(), data.len().to_string());
            "POST"
        } else {
            "GET"
        };
        Self {
            method,
            uri,
            headers,
            body,
        }
    }
    pub fn send(&self, transport: &mut (impl HtsgetTransport + ?Sized)) -> Result<HtsgetResponse> {
        let response = transport.connect(self).map_err(|e| {
            HtsgetRequestError::Io(RuntimeIOException::withMessageAndCause(
                format!(
                    "IOException while attempting htsget download, request: {}",
                    self.uri
                ),
                e,
            ))
        })?;
        Self::parse_response(response)
    }
    pub fn sendWithTransport(&self, transport: &dyn HttpTransport) -> Result<HtsgetResponse> {
        let method = if self.method == "POST" {
            HttpMethod::Post
        } else {
            HttpMethod::Get
        };
        let mut request = HttpRequest::new(method, &self.uri);
        request.headers = self
            .headers
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        request.body = self.body.as_deref();
        let response = transport.execute(request).map_err(|e| {
            HtsgetRequestError::Io(RuntimeIOException::withMessageAndCause(
                format!(
                    "IOException while attempting htsget download, request: {}",
                    self.uri
                ),
                e,
            ))
        })?;
        let status = i32::from(response.status);
        let content_type = response.getHeaderField("Content-Type").map(str::to_owned);
        // HttpURLConnection.getInputStream() is called before the status
        // check. Its HTTP errors therefore precede htsget JSON decoding.
        let input = response.intoInputStream(&self.uri).map_err(|e| {
            HtsgetRequestError::Io(RuntimeIOException::withMessageAndCause(
                "IOException while attempting htsget download",
                e,
            ))
        })?;
        Self::parse_response(HtsgetHttpResponse {
            status,
            content_type,
            input,
        })
    }
    fn parse_response(mut response: HtsgetHttpResponse) -> Result<HtsgetResponse> {
        if let Some(t) = response
            .content_type
            .as_deref()
            .filter(|t| !t.is_empty() && !t.contains(HtsgetRequest::PROTOCOL_VERSION))
        {
            Log::getInstance("HtsgetRequest").warn([format!("Supported htsget protocol version: {}may not be compatible with received content type: {t}",HtsgetRequest::PROTOCOL_VERSION)]);
        }
        let mut raw = Vec::new();
        response.input.read_to_end(&mut raw).map_err(|e| {
            HtsgetRequestError::Io(RuntimeIOException::withMessageAndCause(
                "IOException while attempting htsget download",
                e,
            ))
        })?;
        let json = String::from_utf8_lossy(&raw).replace(['\n', '\r'], "");
        match response.status {
            200 => Ok(HtsgetResponse::parse(&json)?),
            status @ 400..=499 => {
                let error = HtsgetErrorResponse::parse(&json)?;
                Err(HtsgetRequestError::Invalid(format!(
                    "Invalid request, received error code: {status}, error type: {}, message: {}",
                    error.getError().unwrap_or("null"),
                    error.getMessage().unwrap_or("null")
                )))
            }
            status => Err(HtsgetRequestError::IllegalState(format!(
                "Unrecognized status code: {status}"
            ))),
        }
    }
}

#[derive(Clone, Debug)]
pub struct HtsgetRequest {
    endpoint: String,
    format: Option<HtsgetFormat>,
    class: Option<HtsgetClass>,
    pub(super) interval: Option<Interval>,
    fields: BTreeSet<HtsgetRequestField>,
    tags: Vec<String>,
    notags: Vec<String>,
}
impl HtsgetRequest {
    pub const UNMAPPED_UNPLACED_INTERVAL: &'static LazyLock<Interval> = &UNMAPPED;
    pub const PROTOCOL_VERSION: &'static str = "vnd.ga4gh.htsget.v1.2.0";
    pub const ACCEPT_TYPE: &'static str = "application/vnd.ga4gh.htsget.v1.2.0+json";

    pub fn new(endpoint: impl Into<String>) -> Result<Self> {
        let endpoint = endpoint.into();
        check_uri(&endpoint).map_err(HtsgetResponseError::UriSyntax)?;
        Ok(Self {
            endpoint,
            format: None,
            class: None,
            interval: None,
            fields: BTreeSet::new(),
            tags: Vec::new(),
            notags: Vec::new(),
        })
    }
    pub fn getEndpoint(&self) -> &str {
        &self.endpoint
    }
    /// Rebuild the decoded URI components, without adding request parameters.
    pub(in crate::htsjdk::samtools) fn changeScheme(raw: &str, scheme: &str) -> Result<String> {
        check_uri(raw).map_err(HtsgetResponseError::UriSyntax)?;
        let mut endpoint = Endpoint::parse(raw);
        let server = endpoint
            .authority
            .split_once(':')
            .map_or("", |(_, tail)| tail);
        endpoint.authority = format!("{scheme}:{server}");
        endpoint.render_with_query(None)
    }
    pub fn getFormat(&self) -> Option<HtsgetFormat> {
        self.format
    }
    pub fn getDataClass(&self) -> Option<HtsgetClass> {
        self.class
    }
    pub fn getInterval(&self) -> Option<&Interval> {
        self.interval.as_ref()
    }
    pub fn getFields(&self) -> &BTreeSet<HtsgetRequestField> {
        &self.fields
    }
    pub fn getTags(&self) -> &[String] {
        &self.tags
    }
    pub fn getNoTags(&self) -> &[String] {
        &self.notags
    }
    pub fn setFormat(&mut self, format: impl Into<Option<HtsgetFormat>>) {
        self.format = format.into();
    }
    pub fn setDataClass(&mut self, class: impl Into<Option<HtsgetClass>>) {
        self.class = class.into();
    }
    pub fn setInterval(&mut self, interval: Option<&dyn Locatable>) {
        self.interval = interval.map(Interval::fromLocatable);
    }
    pub fn addField(&mut self, field: HtsgetRequestField) {
        self.fields.insert(field);
    }
    pub fn addFields(&mut self, fields: impl IntoIterator<Item = HtsgetRequestField>) {
        self.fields.extend(fields);
    }
    pub fn addTag(&mut self, tag: impl Into<String>) {
        insert_tag(&mut self.tags, tag.into());
    }
    pub fn addTags(&mut self, tags: impl IntoIterator<Item = impl Into<String>>) {
        for tag in tags {
            self.addTag(tag);
        }
    }
    pub fn addNotag(&mut self, tag: impl Into<String>) {
        insert_tag(&mut self.notags, tag.into());
    }
    pub fn addNotags(&mut self, tags: impl IntoIterator<Item = impl Into<String>>) {
        for tag in tags {
            self.addNotag(tag);
        }
    }
    pub fn withFormat(&mut self, format: impl Into<Option<HtsgetFormat>>) -> &mut Self {
        self.setFormat(format);
        self
    }
    pub fn withDataClass(&mut self, class: impl Into<Option<HtsgetClass>>) -> &mut Self {
        self.setDataClass(class);
        self
    }
    pub fn withInterval(&mut self, interval: Option<&dyn Locatable>) -> &mut Self {
        self.setInterval(interval);
        self
    }
    pub fn withField(&mut self, field: HtsgetRequestField) -> &mut Self {
        self.addField(field);
        self
    }
    pub fn withFields(
        &mut self,
        fields: impl IntoIterator<Item = HtsgetRequestField>,
    ) -> &mut Self {
        self.addFields(fields);
        self
    }
    pub fn withTag(&mut self, tag: impl Into<String>) -> &mut Self {
        self.addTag(tag);
        self
    }
    pub fn withTags(&mut self, tags: impl IntoIterator<Item = impl Into<String>>) -> &mut Self {
        self.addTags(tags);
        self
    }
    pub fn withNotag(&mut self, tag: impl Into<String>) -> &mut Self {
        self.addNotag(tag);
        self
    }
    pub fn withNotags(&mut self, tags: impl IntoIterator<Item = impl Into<String>>) -> &mut Self {
        self.addNotags(tags);
        self
    }

    pub fn validateRequest(&self) -> Result<()> {
        if self.class == Some(HtsgetClass::header)
            && (self.interval.is_some()
                || !self.fields.is_empty()
                || !self.tags.is_empty()
                || !self.notags.is_empty())
        {
            return Err(HtsgetRequestError::Invalid("Invalid request: no query parameters except \u{60}format\u{60} may be specified when class=header".into()));
        }
        if let Some(format) = self.format {
            let path = Endpoint::parse(&self.endpoint).path;
            if (path.ends_with(Ext::BAM) || path.ends_with(Ext::CRAM))
                && !matches!(format, HtsgetFormat::BAM | HtsgetFormat::CRAM)
            {
                return Err(HtsgetRequestError::Invalid(format!("Specified reads format: {format} is incompatible with id's file extension {path}")));
            }
            if Ext::VCF_LIST.iter().any(|s| path.ends_with(s))
                && !matches!(format, HtsgetFormat::VCF | HtsgetFormat::BCF)
            {
                return Err(HtsgetRequestError::Invalid(format!("Specified variant format: {format} is incompatible with id's file extension {path}")));
            }
        }
        let overlap = self
            .tags
            .iter()
            .filter(|s| self.notags.contains(s))
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if !overlap.is_empty() {
            return Err(HtsgetRequestError::Invalid(format!(
                "Invalid request: tags and notags overlap in the following fields: {overlap}"
            )));
        }
        Ok(())
    }
    pub fn toURI(&self) -> Result<String> {
        self.validateRequest()?;
        let mut params = Vec::new();
        if let Some(f) = self.format {
            params.push(("format", f.to_string()));
        }
        if let Some(c) = self.class {
            params.push(("class", c.to_string()));
        }
        if let Some(i) = &self.interval {
            if let Some(contig) = i.getContig() {
                params.push(("referenceName", contig.to_owned()));
                if contig != "*" {
                    params.push(("start", i.getStart().wrapping_sub(1).to_string()));
                    if !matches!(i.getEnd(), -1 | i32::MAX) {
                        params.push(("end", i.getEnd().to_string()));
                    }
                }
            }
        }
        if !self.fields.is_empty() {
            params.push((
                "fields",
                self.fields
                    .iter()
                    .map(|v| v.name())
                    .collect::<Vec<_>>()
                    .join(","),
            ));
        }
        if !self.tags.is_empty() {
            params.push(("tags", self.tags.join(",")));
        }
        if !self.notags.is_empty() {
            params.push(("notags", self.notags.join(",")));
        }
        params.sort_by_key(|(k, _)| bucket(k, 16));
        let query = params
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        Endpoint::parse(&self.endpoint).render(&query)
    }
    pub fn getConnection(&self) -> Result<HtsgetHttpRequest> {
        Ok(HtsgetHttpRequest::build(self.toURI()?, None))
    }
    pub fn getResponse(
        &self,
        transport: &mut (impl HtsgetTransport + ?Sized),
    ) -> Result<HtsgetResponse> {
        self.getConnection()?.send(transport)
    }
    pub fn getResponseWithTransport(
        &self,
        transport: &dyn HttpTransport,
    ) -> Result<HtsgetResponse> {
        self.getConnection()?.sendWithTransport(transport)
    }
    pub fn getResponseNative(&self) -> Result<HtsgetResponse> {
        self.getResponseWithTransport(&NativeHttpTransport)
    }
}
fn bucket(key: &str, capacity: usize) -> usize {
    let hash = key
        .encode_utf16()
        .fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(u32::from(c)));
    ((hash ^ (hash >> 16)) as usize) & (capacity - 1)
}
// Java HashSet iterates buckets in table order. Resize above a 3/4 load,
// preserving insertion order for strings that share a bucket.
fn insert_tag(tags: &mut Vec<String>, tag: String) {
    if tags.contains(&tag) {
        return;
    }
    tags.push(tag);
    let mut capacity = 16;
    while tags.len() > capacity / 4 * 3 {
        capacity *= 2;
    }
    tags.sort_by_key(|s| bucket(s, capacity));
}
fn decode(raw: &str) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let data = raw.as_bytes();
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'%' {
            if let Some(byte) = raw
                .get(i + 1..i + 3)
                .and_then(|s| u8::from_str_radix(s, 16).ok())
            {
                bytes.push(byte);
                i += 3;
                continue;
            }
        }
        bytes.push(data[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
fn encode(raw: &str, extra: &str) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_ascii_alphanumeric()
            || "_-!.~'()*;:&=+$,".contains(c)
            || extra.contains(c)
            || !c.is_ascii() && !c.is_control() && !c.is_whitespace()
        {
            out.push(c);
        } else {
            for &b in c.encode_utf8(&mut [0; 4]).as_bytes() {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 15) as usize] as char);
            }
        }
    }
    out
}

struct Endpoint {
    authority: String,
    path: String,
    query: Option<String>,
    fragment: Option<String>,
}
impl Endpoint {
    fn parse(raw: &str) -> Self {
        let (base, fragment) = raw
            .split_once('#')
            .map_or((raw, None), |(s, f)| (s, Some(decode(f))));
        let (base, query) = base
            .split_once('?')
            .map_or((base, None), |(s, q)| (s, Some(decode(q))));
        let mut authority = String::new();
        let rest = match base.split_once(':') {
            Some((scheme, rest)) if !scheme.contains('/') => {
                authority.push_str(scheme);
                authority.push(':');
                rest
            }
            _ => base,
        };
        let path = if let Some(net) = rest.strip_prefix("//") {
            let end = net.find('/').unwrap_or(net.len());
            let host = &net[..end];
            if !host.is_empty() {
                let (user, server) = host
                    .rsplit_once('@')
                    .map_or((None, host), |(u, s)| (Some(u), s));
                if !server.contains('_') {
                    authority.push_str("//");
                    if let Some(user) = user {
                        authority.push_str(&encode(&decode(user), ""));
                        authority.push('@');
                    }
                    if let Some((host, port)) = server
                        .rsplit_once(':')
                        .filter(|(_, port)| !port.contains(']'))
                    {
                        authority.push_str(host);
                        if let Ok(port) = port.parse::<u32>() {
                            authority.push(':');
                            authority.push_str(&port.to_string());
                        }
                    } else {
                        authority.push_str(server);
                    }
                }
            }
            &net[end..]
        } else {
            rest
        };
        Self {
            authority,
            path: decode(path),
            query,
            fragment,
        }
    }
    fn render(self, params: &str) -> Result<String> {
        self.render_with_query(Some(params))
    }
    fn render_with_query(self, params: Option<&str>) -> Result<String> {
        let mut uri = self.authority;
        uri.push_str(&encode(&self.path, "/@"));
        if let Some(q) = self.query {
            uri.push('?');
            uri.push_str(&encode(&q, "/@?[]"));
            if let Some(params) = params {
                uri.push('&');
                uri.push_str(&encode(params, "/@?[]"));
            }
        } else if let Some(params) = params.filter(|s| !s.is_empty()) {
            uri.push('?');
            uri.push_str(&encode(params, "/@?[]"));
        }
        if let Some(fragment) = self.fragment {
            uri.push('#');
            uri.push_str(&encode(&fragment, "/@?[]"));
        }
        check_uri(&uri)
            .map_err(|_| HtsgetRequestError::Invalid("Could not create URI for request".into()))?;
        Ok(uri)
    }
}
