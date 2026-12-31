//! HTSJDK 5.0.0 path and URI handling for the local file system.
//!
//! Local string inputs keep their relative path. The URI is absolute and
//! escaped. Explicit URIs are kept verbatim, including query and fragment.
//! The default provider resolves local files. Opt into the HTTP(S) path
//! syntax of GATK with withHttpPathProvider. It supplies path metadata
//! only. Use withNativeHttpProvider or withHttpTransport to enable read-only
//! HTTP(S) access. The native provider preserves escaped path components,
//! dot segments and query spelling, collapsing repeated path separators.
//! Ordinary local paths
//! remain local.
#![allow(non_snake_case)]
use super::IOPath;
use crate::htsjdk::samtools::{
    seekablestream::{SeekableHTTPStream, SeekableStream},
    util::{decode_utf8, HttpMethod, HttpRequest, HttpTransport, HttpUtils, NativeHttpTransport},
};
use std::{
    fmt,
    fs::File,
    hash::{Hash, Hasher},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

#[derive(Clone, Debug)]
pub struct HtsPathError {
    class: &'static str,
    message: String,
    cause: Option<Arc<io::Error>>,
}
impl HtsPathError {
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
            cause: None,
        }
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> &str {
        &self.message
    }
    pub(super) fn argument(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalArgumentException", message)
    }
    pub(super) fn null_pointer(message: &str) -> Self {
        Self::new("java.lang.NullPointerException", message)
    }
    fn runtime(message: impl Into<String>) -> Self {
        Self::new("java.lang.RuntimeException", message)
    }
    fn io(message: String, error: io::Error) -> Self {
        Self {
            cause: Some(Arc::new(error)),
            ..Self::runtime(message)
        }
    }
}
impl fmt::Display for HtsPathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for HtsPathError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_deref().map(|e| e as &dyn std::error::Error)
    }
}
type Result<T> = std::result::Result<T, HtsPathError>;

/// The URI object used for equality and hashing normalizes percent escape
/// case, scheme and host. Decoded paths are kept separately for file access.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
enum Authority {
    Registry(String),
    Server {
        user: Option<String>,
        host: String,
        port: i32,
    },
}
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
enum Body {
    Opaque(String),
    Hierarchical {
        authority: Option<Authority>,
        path: String,
        query: Option<String>,
    },
}
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct UriKey {
    scheme: String,
    body: Body,
    fragment: Option<String>,
}
impl UriKey {
    fn parse(scheme: &str, rest: &str) -> Option<Self> {
        if rest.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`')
        }) {
            return None;
        }
        let (main, fragment) = split(rest, '#');
        // A relative reference can consist of just a fragment. A URI
        // with a scheme must also have a scheme-specific part.
        if (!scheme.is_empty() && main.is_empty()) || fragment.is_some_and(|f| f.contains('#')) {
            return None;
        }
        for (i, b) in rest.bytes().enumerate() {
            if b == b'%'
                && !rest
                    .as_bytes()
                    .get(i + 1..i + 3)
                    .is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit))
            {
                return None;
            }
        }
        let body = if !scheme.is_empty() && !main.starts_with('/') {
            Body::Opaque(escapes(main))
        } else {
            let (left, query) = split(main, '?');
            let (authority, path) = if let Some(net) = left.strip_prefix("//") {
                let end = net.find('/').unwrap_or(net.len());
                if net.is_empty() && query.is_none() && fragment.is_none() {
                    return None;
                }
                let authority = if end == 0 {
                    None
                } else {
                    Some(parse_authority(&net[..end])?)
                };
                (authority, &net[end..])
            } else {
                (None, left)
            };
            if path.contains(['[', ']']) {
                return None;
            }
            Body::Hierarchical {
                authority,
                path: escapes(path),
                query: query.map(escapes),
            }
        };
        Some(Self {
            scheme: scheme.to_ascii_lowercase(),
            body,
            fragment: fragment.map(escapes),
        })
    }
    fn hashCode(&self) -> i32 {
        let fold = |h: i32, s: &str| {
            s.encode_utf16().fold(h, |acc, ch| {
                acc.wrapping_mul(31).wrapping_add(i32::from(ch))
            })
        };
        let mix = |h: i32, s: &str| h.wrapping_mul(127).wrapping_add(fold(0, s));
        let mut h = fold(0, &self.scheme);
        if let Some(fragment) = &self.fragment {
            h = mix(h, fragment)
        }
        match &self.body {
            Body::Opaque(value) => mix(h, value),
            Body::Hierarchical {
                authority,
                path,
                query,
            } => {
                h = mix(h, path);
                if let Some(query) = query {
                    h = mix(h, query)
                }
                match authority {
                    None => h,
                    Some(Authority::Registry(value)) => mix(h, value),
                    Some(Authority::Server { user, host, port }) => {
                        if let Some(user) = user {
                            h = mix(h, user)
                        }
                        fold(h, host).wrapping_add(1949i32.wrapping_mul(*port))
                    }
                }
            }
        }
    }
}
fn parse_authority(value: &str) -> Option<Authority> {
    let registry = || Some(Authority::Registry(escapes(value)));
    let (user, server) = value
        .rsplit_once('@')
        .map_or((None, value), |(u, s)| (Some(escapes(u)), s));
    let (host, port) = if server.starts_with('[') {
        let end = server.find(']')?;
        let addr = server[1..end].split('%').next()?;
        addr.parse::<std::net::Ipv6Addr>().ok()?;
        let rest = &server[end + 1..];
        let port = if rest.is_empty() {
            None
        } else {
            Some(rest.strip_prefix(':')?)
        };
        (&server[..=end], port)
    } else {
        if server.contains(['[', ']']) {
            return None;
        }
        let (host, port) = split(server, ':');
        let labels = host.strip_suffix('.').unwrap_or(host);
        if !labels.split('.').all(|s| {
            !s.is_empty()
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }) {
            return registry();
        }
        if labels.contains('.')
            && labels.rsplit('.').next()?.as_bytes()[0].is_ascii_digit()
            && labels.parse::<std::net::Ipv4Addr>().is_err()
        {
            return registry();
        }
        (host, port)
    };
    let port = match port {
        None | Some("") => -1,
        Some(p) => match p.parse::<i32>() {
            Ok(n) if p.bytes().all(|b| b.is_ascii_digit()) => n,
            // A bracketed IPv6 address cannot fall back to a registry authority.
            _ if host.starts_with('[') => return None,
            _ => return registry(),
        },
    };
    Some(Authority::Server {
        user,
        host: host.to_ascii_lowercase(),
        port,
    })
}
fn split(s: &str, separator: char) -> (&str, Option<&str>) {
    s.split_once(separator)
        .map_or((s, None), |(a, b)| (a, Some(b)))
}
fn escapes(value: &str) -> String {
    let mut encoded = value.to_owned();
    for (i, b) in value.bytes().enumerate() {
        if b == b'%' {
            encoded[i + 1..i + 3].make_ascii_uppercase()
        }
    }
    encoded
}
fn decode(path: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(path.len());
    let mut chars = path.bytes();
    while let Some(c) = chars.next() {
        if c == b'%' {
            // Only validated URI components reach this function.
            let mut nibble =
                || u8::try_from(char::from(chars.next().unwrap()).to_digit(16).unwrap()).unwrap();
            bytes.push(nibble() * 16 + nibble());
        } else {
            bytes.push(c)
        }
    }
    bytes
}
fn encode(path: &str) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'();/:@&=+$,".contains(&b) {
            out.push(b.into())
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize].into());
            out.push(HEX[(b & 15) as usize].into());
        }
    }
    out
}
fn clean_path(bytes: &[u8]) -> PathBuf {
    normalize_path(bytes, true)
}
fn normalize_path(bytes: &[u8], strip_trailing: bool) -> PathBuf {
    // POSIX Paths.get removes repeated and trailing slashes but preserves
    // relative . and .. components without resolving symlinks.
    let mut path = Vec::with_capacity(bytes.len());
    for &b in bytes {
        if b != b'/' || path.last() != Some(&b'/') {
            path.push(b)
        }
    }
    if strip_trailing && path.len() > 1 && path.last() == Some(&b'/') {
        path.pop();
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(path))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&path).as_ref())
    }
}
fn valid_scheme(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
}
fn check_scheme(raw: &str) -> Result<()> {
    let Some((scheme, rest)) = raw.split_once("://") else {
        return Ok(());
    };
    if raw == "://" {
        return Err(HtsPathError::argument(":// is not a valid path."));
    }
    if rest.is_empty() {
        return Err(HtsPathError::argument(format!(
            "A path consisting of only a scheme is not allowed: {raw}"
        )));
    }
    if scheme.is_empty() {
        return Err(HtsPathError::argument(format!(
            "Malformed path {raw} includes an empty scheme."
        )));
    }
    if scheme != "file" {
        return Err(HtsPathError::argument(format!("Malformed path {raw} includes a scheme: {scheme}:// but was an invalid URI.\nCheck that it is fully encoded.")));
    }
    Ok(())
}
fn resolve(key: &UriKey, uri: &str) -> Result<PathBuf> {
    if key.scheme != "file" {
        let scheme = &uri[..key.scheme.len()];
        return Err(HtsPathError::new(
            "java.nio.file.FileSystemNotFoundException",
            format!("Provider \"{scheme}\" not installed"),
        ));
    }
    let Body::Hierarchical {
        authority,
        path,
        query,
    } = &key.body
    else {
        return Err(HtsPathError::argument("URI is not hierarchical"));
    };
    if authority.is_some() {
        return Err(HtsPathError::argument("URI has an authority component"));
    }
    // The JDK file provider rejects a fragment before checking for a query.
    if key.fragment.is_some() {
        return Err(HtsPathError::argument("URI has a fragment component"));
    }
    if query.is_some() {
        return Err(HtsPathError::argument("URI has a query component"));
    }
    if path.is_empty() {
        return Err(HtsPathError::argument("URI path component is empty"));
    }
    // The Unix JDK resolves this exact prefix from the escaped bytes.
    // Other spellings go through File(URI) and its decoded text path.
    if !uri.starts_with("file:///") {
        let text = decode_utf8(decode(path));
        let native = clean_path(text.as_bytes());
        if text.contains('\0') {
            return Err(HtsPathError::new(
                "java.nio.file.InvalidPathException",
                format!("Nul character not allowed: {}", native.display()),
            ));
        }
        return Ok(native);
    }
    // UnixUriUtils drops one literal trailing slash before percent
    // decoding. A decoded slash or the second of a pair survives.
    let path = if path.len() > 1 {
        path.strip_suffix('/').unwrap_or(path)
    } else {
        path
    };
    if !path.is_ascii() {
        // A percent-encoded NUL can be the first invalid byte.
        let prefix = path
            .as_bytes()
            .split(|b| !b.is_ascii())
            .next()
            .unwrap_or_default();
        if prefix.windows(3).any(|b| b == b"%00") {
            return Err(HtsPathError::argument("Nul character not allowed"));
        }
        return Err(HtsPathError::argument("Bad escape"));
    }
    let bytes = decode(path);
    if bytes.contains(&0) {
        return Err(HtsPathError::argument("Nul character not allowed"));
    }
    Ok(normalize_path(&bytes, false))
}

/// The two basic file types exposed by Google's storage NIO provider.
/// Only the object's metadata is read. No object contents are requested.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GcsFileAttributes {
    Object,
    Directory,
}

impl GcsFileAttributes {
    pub fn isOther(self) -> bool {
        match self {
            Self::Object | Self::Directory => false,
        }
    }
}

// The object name is one path segment in the JSON API, even for nested
// objects. The prefix parameter may retain '/' but must escape '&' and '+'.
fn gcs_encode(text: &str, prefix: bool) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut result = String::with_capacity(text.len());
    for byte in text.bytes() {
        let safe = if prefix {
            b"-_.~!$'()*,;:@/?".as_slice()
        } else {
            b"-_.~!$&'()*+,;=:@".as_slice()
        };
        if byte.is_ascii_alphanumeric() || safe.contains(&byte) {
            result.push(byte as char);
        } else {
            result.push('%');
            result.push(DIGITS[usize::from(byte >> 4)] as char);
            result.push(DIGITS[usize::from(byte & 15)] as char);
        }
    }
    result
}

fn gcs_metadata(
    transport: &dyn HttpTransport,
    url: &str,
    object: bool,
) -> Result<Option<serde_json::Value>> {
    const STORAGE: &str = "com.google.cloud.storage.StorageException";
    let response = transport
        .execute(HttpRequest::new(HttpMethod::Get, url))
        .map_err(|e| HtsPathError::new(STORAGE, e.getMessage()))?;
    if object && response.status == 404 {
        return Ok(None);
    }
    let value = serde_json::from_reader::<_, serde_json::Value>(response.body);
    if !(200..300).contains(&response.status) {
        let message = value
            .as_ref()
            .ok()
            .and_then(|v| v.pointer("/error/message"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&response.reason);
        return Err(HtsPathError::new(STORAGE, message));
    }
    value
        .map(Some)
        .map_err(|e| HtsPathError::new(STORAGE, e.to_string()))
}

impl HtsPath {
    /// Resolve the default GCS NIO pseudo-directory policy for a validated
    /// bucket and decoded path. The supplied transport determines authentication.
    /// Passing NativeHttpTransport reads publicly accessible metadata.
    pub fn readGcsAttributes(
        bucket: &str,
        path: &str,
        transport: &dyn HttpTransport,
    ) -> Result<GcsFileAttributes> {
        if bucket.is_empty()
            || matches!(bucket, "." | "..")
            || !bucket
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        {
            return Err(HtsPathError::argument("Invalid GCS bucket name"));
        }
        let key = path.strip_prefix('/').unwrap_or(path);
        if key.is_empty() {
            return Ok(GcsFileAttributes::Directory);
        }
        let base = format!("https://storage.googleapis.com/storage/v1/b/{bucket}/o");
        let invalid = key
            .strip_suffix('/')
            .unwrap_or(key)
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."));
        if !invalid {
            let url = format!("{base}/{}?projection=full", gcs_encode(key, false));
            if gcs_metadata(transport, &url, true)?
                .as_ref()
                .and_then(|metadata| metadata.get("size"))
                .is_some_and(|size| !size.is_null())
            {
                return Ok(GcsFileAttributes::Object);
            }
        }
        // The NIO provider treats trailing separators and terminal dot
        // components as directories. Otherwise it checks for a child.
        if matches!(key.rsplit('/').next(), Some("" | "." | "..")) {
            return Ok(GcsFileAttributes::Directory);
        }
        let url = format!(
            "{base}?maxResults=1&prefix={}/&projection=full",
            gcs_encode(key, true)
        );
        if gcs_metadata(transport, &url, false)?
            .as_ref()
            .and_then(|v| v.get("items"))
            .and_then(serde_json::Value::as_array)
            .is_some_and(|items| !items.is_empty())
        {
            return Ok(GcsFileAttributes::Directory);
        }
        if invalid {
            return Err(HtsPathError::argument(format!("I/O not allowed on dot-dirs or extra slashes when !permitEmptyPathComponents: {path}")));
        }
        Err(HtsPathError::new(
            "java.nio.file.NoSuchFileException",
            format!("gs://{bucket}/{key}"),
        ))
    }
}

#[derive(Clone)]
struct ProviderTransport(Arc<dyn HttpTransport>);
impl fmt::Debug for ProviderTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HttpTransport(..)")
    }
}

#[derive(Debug)]
pub struct HtsPath {
    raw: String,
    uri: String,
    key: UriKey,
    decoded: Option<String>,
    cached_path: OnceLock<PathBuf>,
    // The provider's transport target is independent of any local override.
    http_path: Option<Arc<Result<PathBuf>>>,
    transport: Option<ProviderTransport>,
    failure: OnceLock<String>,
}
impl HtsPath {
    pub fn new(raw: &str) -> Result<Self> {
        if let Some((scheme, rest)) = raw.split_once(':').filter(|(s, _)| valid_scheme(s)) {
            if let Some(key) = UriKey::parse(scheme, rest) {
                let decoded = match &key.body {
                    Body::Hierarchical { path, .. } => Some(decode_utf8(decode(path))),
                    Body::Opaque(_) => None,
                };
                return Ok(Self {
                    raw: raw.into(),
                    uri: raw.into(),
                    key,
                    decoded,
                    cached_path: OnceLock::new(),
                    http_path: None,
                    transport: None,
                    failure: OnceLock::new(),
                });
            }
            check_scheme(raw)?;
        } else if raw.contains("://") {
            // HTSJDK checks for a problematic scheme only after URI
            // parsing fails. The separator can be part of a relative
            // path, query or fragment, including an otherwise invalid one.
            let first = raw.find([':', '/', '?', '#']);
            if first.is_some_and(|i| raw.as_bytes()[i] == b':') || UriKey::parse("", raw).is_none()
            {
                check_scheme(raw)?;
            }
        }
        if let Some(index) = raw.find('\0') {
            let units = raw[..index].encode_utf16().count();
            return Err(HtsPathError::argument(format!(
                "{raw} can't be interpreted as a local file (Nul character not allowed: {raw}) or as a URI (Illegal character in path at index {units}: {raw})."
            )));
        }
        let path = clean_path(raw.as_bytes());
        let absolute = if path.is_absolute() {
            path.clone()
        } else {
            std::env::current_dir()
                .map_err(|e| HtsPathError::io("Could not resolve absolute path".into(), e))?
                .join(&path)
        };
        let mut decoded = absolute.to_string_lossy().into_owned();
        if !decoded.ends_with('/') && absolute.is_dir() {
            decoded.push('/')
        }
        let encoded = encode(&decoded);
        let uri = format!("file://{encoded}");
        let key = UriKey {
            scheme: "file".into(),
            body: Body::Hierarchical {
                authority: None,
                path: encoded,
                query: None,
            },
            fragment: None,
        };
        Ok(Self {
            raw: raw.into(),
            uri,
            key,
            decoded: Some(decoded),
            cached_path: OnceLock::from(path),
            http_path: None,
            transport: None,
            failure: OnceLock::new(),
        })
    }
    /// Resolve HTTP(S) URI metadata using GATK's HTTP filesystem conventions.
    /// This is a per-identifier choice. For HTTP(S), toPath returns the
    /// provider's textual path including scheme and authority. It is not a
    /// local filename. No connection is made, even when opening a stream.
    pub fn withHttpPathProvider(raw: &str) -> Result<Self> {
        let mut path = Self::new(raw)?;
        if matches!(path.key.scheme.as_str(), "http" | "https") {
            path.http_path = Some(Arc::new(match &path.key.body {
                Body::Hierarchical {
                    authority: Some(_), ..
                } => {
                    // The filesystem collapses repeated path separators,
                    // independently of the original URI and its query.
                    let start = path.key.scheme.len() + 3;
                    let rest = &path.uri[start..];
                    let end = rest.find(['?', '#']).unwrap_or(rest.len());
                    let mut name = String::with_capacity(path.uri.len());
                    name.push_str(&path.key.scheme);
                    name.push_str("://");
                    let mut slash = false;
                    for ch in rest[..end].chars() {
                        if ch != '/' || !slash {
                            name.push(ch);
                        }
                        slash = ch == '/';
                    }
                    name.push_str(&rest[end..]);
                    Ok(PathBuf::from(name))
                }
                _ => Err(HtsPathError::argument("HTTP path requires an authority")),
            }));
        }
        Ok(path)
    }
    /// Opt into HTTP(S) input with the native read-only filesystem client.
    /// Construction never connects. Non-HTTP paths keep the ordinary behavior.
    pub fn withNativeHttpProvider(raw: &str) -> Result<Self> {
        Self::withHttpTransport(raw, Arc::new(NativeHttpTransport))
    }

    /// Use a caller-selected HTTP(S) filesystem transport for this identifier.
    /// Path copies retain the transport. Metadata-only identifiers are unchanged.
    pub fn withHttpTransport(raw: &str, transport: Arc<dyn HttpTransport>) -> Result<Self> {
        let mut path = Self::withHttpPathProvider(raw)?;
        if path.http_path.is_some() {
            path.toPath()?;
            path.transport = Some(ProviderTransport(transport));
        }
        Ok(path)
    }

    pub fn fromNullable(raw: Option<&str>) -> Result<Self> {
        Self::new(raw.ok_or_else(|| HtsPathError::argument("object cannot be null."))?)
    }
    /// The Java copy constructor shares the URI but discards the cached
    /// relative Path, so the copy resolves through its absolute file URI.
    pub fn copyOf(original: &Self) -> Self {
        Self {
            raw: original.raw.clone(),
            uri: original.uri.clone(),
            key: original.key.clone(),
            decoded: original.decoded.clone(),
            cached_path: OnceLock::new(),
            http_path: original.http_path.clone(),
            transport: original.transport.clone(),
            failure: OnceLock::new(),
        }
    }
    pub fn hashCode(&self) -> i32 {
        self.key.hashCode()
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    /// Return the resolved path without triggering provider resolution.
    /// As in HtsPath's protected getter, a copy starts with an empty cache.
    pub fn getCachedPath(&self) -> Option<&Path> {
        self.cached_path.get().map(PathBuf::as_path)
    }
    /// Replace or clear the cached path without changing the URI or the
    /// failure message recorded by an earlier isPath call. Exclusive access
    /// prevents invalidating a path borrowed by another caller.
    pub fn setCachedPath(&mut self, path: Option<PathBuf>) {
        self.cached_path = path.map_or_else(OnceLock::new, OnceLock::from);
    }
    fn provider_uri(&self) -> &str {
        self.http_path
            .as_deref()
            .and_then(|p| p.as_ref().ok())
            .and_then(|path| path.to_str())
            .unwrap_or(&self.uri)
    }
    fn access(&self) -> Result<&Path> {
        if self.http_path.is_some() {
            return Err(HtsPathError::new(
                "java.lang.UnsupportedOperationException",
                format!("No native transport installed for {}", self.getScheme()),
            ));
        }
        if !self.isPath() {
            return Err(HtsPathError::runtime(self.getToPathFailureReason()));
        }
        self.toPath()
    }
}
impl Clone for HtsPath {
    fn clone(&self) -> Self {
        Self::copyOf(self)
    }
}
impl fmt::Display for HtsPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}
impl PartialEq for HtsPath {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}
impl Eq for HtsPath {}
impl Hash for HtsPath {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state)
    }
}
impl IOPath for HtsPath {
    fn getURI(&self) -> &str {
        &self.uri
    }
    fn getRawInputString(&self) -> &str {
        &self.raw
    }
    fn getScheme(&self) -> &str {
        &self.uri[..self.key.scheme.len()]
    }
    fn getURIPath(&self) -> Option<&str> {
        self.decoded.as_deref()
    }
    fn hasFileSystemProvider(&self) -> bool {
        self.key.scheme == "file" || self.http_path.is_some()
    }
    fn isPath(&self) -> bool {
        match self.toPath() {
            Ok(_) => true,
            Err(error) => {
                let _ = self.failure.set(error.message);
                false
            }
        }
    }
    fn toPath(&self) -> Result<&Path> {
        if let Some(path) = self.getCachedPath() {
            return Ok(path);
        }
        // Cache only successful lookups. Path failures are retried, and
        // only isPath records a persistent diagnostic.
        let path = match self.http_path.as_deref() {
            Some(provider) => provider.clone()?,
            None => resolve(&self.key, &self.uri)?,
        };
        Ok(self.cached_path.get_or_init(|| path).as_path())
    }
    fn getToPathFailureReason(&self) -> String {
        if let Some(message) = self.failure.get() {
            return message.clone();
        }
        match self.toPath() {
            Ok(_) => format!("'{}' appears to be a valid Path", self.raw),
            // Java catches InvalidPathException through its parent type.
            Err(e) if e.class == "java.nio.file.InvalidPathException" => {
                format!("IllegalArgumentException: {e}")
            }
            Err(e) => {
                let kind = e.class.rsplit('.').next().unwrap_or("UserException");
                format!("{kind}: {e}")
            }
        }
    }
    fn providerExists(&self) -> Option<bool> {
        let transport = self.transport.as_ref()?;
        let request = HttpRequest::new(HttpMethod::Head, self.provider_uri());
        Some(
            HttpUtils::providerRequest(transport.0.as_ref(), request)
                .is_ok_and(|r| r.status == 200),
        )
    }

    fn providerSibling(&self, uri: &str) -> Result<Self> {
        if self.http_path.is_none() {
            return Self::new(uri);
        }
        let mut sibling = Self::withHttpPathProvider(uri)?;
        // A caller-selected transport belongs only to this origin.
        let same_authority = matches!((&self.key.body, &sibling.key.body),
            (Body::Hierarchical { authority: Some(first), .. },
             Body::Hierarchical { authority: Some(second), .. }) if first == second);
        if !same_authority || self.key.scheme != sibling.key.scheme {
            return Err(HtsPathError::argument(
                "A provider sibling must have the same origin",
            ));
        }
        sibling.transport = self.transport.clone();
        Ok(sibling)
    }

    fn openProviderStream(&self) -> Option<io::Result<Box<dyn SeekableStream + Send>>> {
        self.transport.as_ref().map(|transport| {
            SeekableHTTPStream::openProvider(self.provider_uri(), transport.0.clone())
        })
    }

    fn getInputStream(&self) -> Result<Box<dyn Read + Send>> {
        if let Some(transport) = &self.transport {
            return SeekableHTTPStream::openProviderInput(self.provider_uri(), &transport.0)
                .map_err(|error| {
                    HtsPathError::io(
                        format!(
                            "Could not create open input stream for {} (as URI {})",
                            self.raw, self.uri
                        ),
                        error,
                    )
                });
        }
        let file = File::open(self.access()?).map_err(|e| {
            HtsPathError::io(
                format!(
                    "Could not create open input stream for {} (as URI {})",
                    self.raw, self.uri
                ),
                e,
            )
        })?;
        Ok(Box::new(file))
    }
    fn getOutputStream(&self) -> Result<Box<dyn Write + Send>> {
        if self.transport.is_some() {
            // The Java provider lists these options in unspecified Set order.
            return Err(HtsPathError::new("java.lang.UnsupportedOperationException",
                "Only READ is supported for HttpFileSystemProvider, but [WRITE, CREATE, TRUNCATE_EXISTING] options(s) are provided"));
        }
        let file = File::create(self.access()?).map_err(|e| {
            HtsPathError::io(
                format!(
                    "Could not open output stream for {} (as URI {})",
                    self.raw, self.uri
                ),
                e,
            )
        })?;
        Ok(Box::new(file))
    }
}
