//! htsget 1.2 response metadata and lazy data, HTTP and HTTPS streams.
//!
//! Parsing supports JSON plus common org.json tokener extensions, including
//! single quotes and bare tokens. Nesting is bounded and duplicate keys are
//! rejected. Decimal text is retained. Malformed token diagnostics can differ.
//! HTTP(S) metadata can be inspected without opening any connections.
#![allow(non_snake_case)]
use super::super::{
    HttpMethod, HttpRequest, HttpTransport, NativeHttpTransport, RuntimeIOException,
};
use super::{HtsgetClass, HtsgetFormat, HtsgetMalformedResponseException as Malformed};
use crate::htsjdk::io::{HtsPath, IOPath};
use base64::{
    alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    Engine,
};
use serde_json::{Map, Value};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    error::Error,
    fmt,
    io::{self, Cursor, Read},
    sync::Arc,
};

type Result<T> = std::result::Result<T, HtsgetResponseError>;
type Object = Map<String, Value>;

#[derive(Debug)]
pub enum HtsgetResponseError {
    Malformed(Malformed),
    IllegalState(Malformed),
    IllegalArgument(String),
    Json(String),
    UriSyntax(String),
    NullPointer(Option<String>),
    Unsupported(&'static str),
    Io(RuntimeIOException),
}
impl HtsgetResponseError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Malformed(e) => e.getClassName(),
            Self::IllegalState(_) => "java.lang.IllegalStateException",
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::Json(_) => "org.json.JSONException",
            Self::UriSyntax(_) => "java.net.URISyntaxException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::Unsupported(_) => "java.lang.UnsupportedOperationException",
            // Block.getData wraps failures while opening a URL. Reads on an
            // already opened stream propagate the checked I/O error instead.
            Self::Io(e) if e.getCause().is_some_and(|cause| cause.is::<io::Error>()) => {
                "java.io.IOException"
            }
            Self::Io(e) => e.getClassName(),
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Malformed(e) => e.getMessage().map(str::to_owned),
            Self::IllegalState(cause) => Some(cause.toString()),
            Self::IllegalArgument(s) | Self::Json(s) | Self::UriSyntax(s) => Some(s.clone()),
            Self::NullPointer(message) => message.clone(),
            Self::Unsupported(message) => Some((*message).to_owned()),
            Self::Io(e) => e.getMessage().map(str::to_owned),
        }
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.source()
    }
    fn malformed(message: impl Into<String>) -> Self {
        Self::Malformed(Malformed::withMessage(message))
    }
}
impl fmt::Display for HtsgetResponseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            self.getMessage()
                .as_deref()
                .unwrap_or_else(|| self.className()),
        )
    }
}
impl Error for HtsgetResponseError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Malformed(e) => e.getCause(),
            Self::IllegalState(e) => Some(e),
            Self::Io(e) => e.getCause(),
            _ => None,
        }
    }
}

fn json_position(raw: &str, reason: &str, end: usize) -> HtsgetResponseError {
    let prefix = &raw[..end];
    let index = prefix.encode_utf16().count();
    let lines = prefix.replace("\r\n", "\n").replace('\r', "\n");
    let line = lines.bytes().filter(|&b| b == b'\n').count() + 1;
    let character = lines
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .encode_utf16()
        .count()
        + usize::from(line == 1);
    HtsgetResponseError::Json(format!(
        "{reason} at {index} [character {character} line {line}]"
    ))
}

// serde_json validates all token boundaries, escapes and nesting first.
// A second pass over its validated text detects keys that Value would
// otherwise overwrite, including escape-equivalent spellings.
fn reject_duplicates(raw: &str) -> Result<()> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut stack: Vec<HashSet<String>> = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'{' => stack.push(HashSet::new()),
            b'}' => {
                stack.pop();
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                let end = i + 1;
                let mut colon = end;
                while bytes.get(colon).is_some_and(u8::is_ascii_whitespace) {
                    colon += 1;
                }
                if bytes.get(colon) == Some(&b':') {
                    if let Some(keys) = stack.last_mut() {
                        let key: String = serde_json::from_str(&raw[start..end])
                            .map_err(|e| HtsgetResponseError::Json(e.to_string()))?;
                        if !keys.insert(key.clone()) {
                            return Err(json_position(
                                raw,
                                &format!("Duplicate key \"{key}\""),
                                colon + 1,
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    Ok(())
}
pub(super) fn parse_object(raw: &str) -> Result<Object> {
    let first = raw.trim_start_matches(|c: char| c <= ' ');
    if !first.starts_with('{') {
        let end = raw.len() - first.len() + first.chars().next().map_or(0, char::len_utf8);
        return Err(json_position(
            raw,
            "A JSONObject text must begin with '{'",
            end,
        ));
    }
    if let Ok(object) = serde_json::from_str::<Object>(raw) {
        reject_duplicates(raw)?;
        return Ok(object);
    }
    // The Java JSONObject(String) constructor stops at its closing brace.
    Tokener {
        text: raw,
        orders: None,
        cursor: raw.len() - first.len() + 1,
    }
    .object(1)
}

// org.json's default tokener accepts single-quoted and bare values,
// semicolons between object members, omitted array entries and trailing
// separators. This bounded fallback never evaluates strings or comments.
struct Tokener<'a> {
    text: &'a str,
    cursor: usize,
    orders: Option<Vec<Vec<String>>>,
}

/// BundleJSON needs each object in source insertion order, including
/// nested objects converted by JSONObject.optString. The lists are in
/// preorder. An empty list means the parsed map already retains the
/// source order. Native htsget parsing leaves order tracking disabled.
pub(crate) fn ordered_json_documents(text: &str) -> Result<(Value, Vec<Vec<String>>)> {
    let mut parser = Tokener {
        text,
        cursor: 0,
        orders: Some(Vec::new()),
    };
    let value = parser.value(0)?;
    Ok((value, parser.orders.unwrap()))
}
impl Tokener<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.cursor..].chars().next()
    }
    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.cursor += c.len_utf8();
        Some(c)
    }
    fn skip_space(&mut self) {
        while self.peek().is_some_and(|c| c <= ' ' && c != '\0') {
            self.next();
        }
    }
    fn error(&self, reason: &str) -> HtsgetResponseError {
        json_position(self.text, reason, self.cursor)
    }
    fn quoted(&mut self, quote: char) -> Result<String> {
        let mut normalized = String::from("\"");
        while let Some(c) = self.next() {
            if c == quote {
                normalized.push('"');
                return serde_json::from_str(&normalized)
                    .map_err(|_| self.error("Illegal escape."));
            }
            match c {
                '\r' | '\n' | '\0' => return Err(self.error("Unterminated string")),
                '\\' => match self.next() {
                    Some('\'') => normalized.push('\''),
                    Some(esc @ ('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u')) => {
                        normalized.push('\\');
                        normalized.push(esc);
                    }
                    _ => return Err(self.error("Illegal escape.")),
                },
                '"' => normalized.push_str("\\\""),
                c if c < ' ' => normalized.push_str(&format!("\\u{:04x}", u32::from(c))),
                _ => normalized.push(c),
            }
        }
        Err(self.error("Unterminated string"))
    }
    fn value(&mut self, depth: usize) -> Result<Value> {
        if depth >= 128 {
            return Err(self.error("JSON nesting is too deep"));
        }
        self.skip_space();
        match self.peek() {
            Some('{') => {
                self.next();
                self.object(depth + 1).map(Value::Object)
            }
            Some('[') => {
                self.next();
                self.array(depth + 1).map(Value::Array)
            }
            Some(c @ ('"' | '\'')) => {
                self.next();
                self.quoted(c).map(Value::String)
            }
            _ => {
                let start = self.cursor;
                while self
                    .peek()
                    .is_some_and(|c| c >= ' ' && !",:]}/\\\"[{;=#".contains(c))
                {
                    self.next();
                }
                let raw = self.text[start..self.cursor].trim_matches(|c: char| c <= ' ');
                if raw.is_empty() {
                    return Err(self.error("Missing value"));
                }
                if raw.eq_ignore_ascii_case("null") {
                    return Ok(Value::Null);
                }
                if raw.eq_ignore_ascii_case("true") {
                    return Ok(Value::Bool(true));
                }
                if raw.eq_ignore_ascii_case("false") {
                    return Ok(Value::Bool(false));
                }
                if raw
                    .as_bytes()
                    .first()
                    .is_some_and(|b| b.is_ascii_digit() || *b == b'-')
                {
                    if let Ok(n) = serde_json::from_str::<serde_json::Number>(raw) {
                        return Ok(Value::Number(n));
                    }
                }
                Ok(Value::String(raw.to_owned()))
            }
        }
    }
    fn object(&mut self, depth: usize) -> Result<Object> {
        let mut object = Object::new();
        let slot = self.orders.as_mut().map(|lists| {
            lists.push(Vec::new());
            lists.len() - 1
        });
        loop {
            self.skip_space();
            match self.peek() {
                None | Some('\0') => return Err(self.error("A JSONObject text must end with '}'")),
                Some('}') => {
                    self.next();
                    return Ok(object);
                }
                _ => {}
            }
            let before_key = self.orders.as_ref().map_or(0, Vec::len);
            let key = match self.value(depth)? {
                Value::String(key) => key,
                other => json_text(&other),
            };
            if let Some(lists) = &mut self.orders {
                // An accepted non-string key becomes text, not a child object.
                lists.truncate(before_key);
            }
            self.skip_space();
            if self.next() != Some(':') {
                return Err(self.error("Expected a ':' after a key"));
            }
            if object.contains_key(&key) {
                return Err(self.error(&format!("Duplicate key \"{key}\"")));
            }
            if let (Some(lists), Some(index)) = (&mut self.orders, slot) {
                // A natural ordering needs no duplicate key strings. Store
                // a permutation only from the first out-of-order key.
                let names = &mut lists[index];
                if !names.is_empty() {
                    names.push(key.clone());
                } else if object.keys().next_back().is_some_and(|last| last > &key) {
                    names.extend(object.keys().cloned());
                    names.push(key.clone());
                }
            }
            object.insert(key, self.value(depth)?);
            self.skip_space();
            match self.next() {
                Some(',' | ';') => {}
                Some('}') => return Ok(object),
                _ => return Err(self.error("Expected a ',' or '}'")),
            }
        }
    }
    fn array(&mut self, depth: usize) -> Result<Vec<Value>> {
        let mut array = Vec::new();
        loop {
            self.skip_space();
            match self.peek() {
                Some(']') => {
                    self.next();
                    return Ok(array);
                }
                None if self.orders.is_some() => return Err(self.error("Expected a ',' or ']'")),
                Some(',') => array.push(Value::Null),
                _ => array.push(self.value(depth)?),
            }
            self.skip_space();
            match self.next() {
                Some(',') => {}
                Some(']') => return Ok(array),
                _ => return Err(self.error("Expected a ',' or ']'")),
            }
        }
    }
}

// The compact JSONObject diagnostic uses hash-bucket traversal rather
// than lexical key sorting. Colliding keys have no specified order.
fn entries(object: &Object) -> Vec<(&String, &Value)> {
    let mut list = object.iter().collect::<Vec<_>>();
    let mut capacity = 16usize;
    while list.len() > capacity / 4 * 3 {
        capacity = capacity.saturating_mul(2);
    }
    list.sort_by_key(|(key, _)| {
        let h = key
            .encode_utf16()
            .fold(0u32, |v, c| v.wrapping_mul(31).wrapping_add(u32::from(c)));
        ((h ^ (h >> 16)) as usize) & (capacity - 1)
    });
    list
}
pub(super) fn json_text(v: &Value) -> String {
    match v {
        Value::Object(o) => compact(o),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(json_text).collect::<Vec<_>>().join(",")
        ),
        Value::String(_) => v.to_string().replace("</", "<\\/"),
        _ => v.to_string(),
    }
}
fn compact(o: &Object) -> String {
    let fields = entries(o)
        .into_iter()
        .map(|(key, v)| {
            format!(
                "{}:{}",
                json_text(&Value::String(key.clone())),
                json_text(v)
            )
        })
        .collect::<Vec<_>>();
    format!("{{{}}}", fields.join(","))
}
pub(super) fn opt_string(object: &Object, key: &str) -> Option<String> {
    match object.get(key)? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(json_text(other)),
    }
}
fn map_text(v: &Value) -> String {
    match v {
        Value::Object(o) => format!(
            "{{{}}}",
            entries(o)
                .into_iter()
                .map(|(k, v)| format!("{k}={}", map_text(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(map_text).collect::<Vec<_>>().join(", ")
        ),
        Value::String(s) => s.clone(),
        _ => v.to_string(),
    }
}

pub(super) fn check_uri(value: &str) -> std::result::Result<(), String> {
    let mut section = "path";
    let scheme = value
        .split_once(':')
        .filter(|(s, _)| !s.contains(['/', '?', '#']));
    if let Some((s, rest)) = scheme {
        if s.is_empty() {
            return Err(format!("Expected scheme name at index 0: {value}"));
        }
        if let Some((i, _)) = s.char_indices().find(|&(i, c)| {
            !(c.is_ascii_alphabetic() || i > 0 && (c.is_ascii_digit() || "+.-".contains(c)))
        }) {
            return Err(format!(
                "Illegal character in scheme name at index {i}: {value}"
            ));
        }
        if rest.is_empty() {
            return Err(format!(
                "Expected scheme-specific part at index {}: {value}",
                s.len() + 1
            ));
        }
        if !rest.starts_with('/') {
            section = "opaque part";
        }
    }
    for (i, c) in value.char_indices() {
        let reason = if c == '%'
            && !value
                .as_bytes()
                .get(i + 1..i + 3)
                .is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit))
        {
            Some("Malformed escape pair".to_owned())
        } else if c.is_control()
            || c.is_whitespace()
            || matches!(c, '<' | '>' | '{' | '}' | '"' | '\\' | '^' | '|' | '\u{60}')
            || (c == '#' && section == "fragment")
        {
            Some(format!("Illegal character in {section}"))
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(format!(
                "{reason} at index {}: {value}",
                value[..i].encode_utf16().count()
            ));
        }
        if c == '#' {
            section = "fragment";
        }
        if c == '?' && section == "path" {
            section = "query";
        }
    }
    if scheme.is_some() && !HtsPath::new(value).is_ok_and(|p| p.getURI() == value) {
        return Err(format!("Invalid URI: {value}"));
    }
    Ok(())
}
fn decode_base64(encoded: &str) -> Result<Vec<u8>> {
    let bad = HtsgetResponseError::IllegalArgument;
    let wrong = || bad("Input byte array has wrong 4-byte ending unit".into());
    let bytes = encoded.as_bytes();
    if bytes.len() == 1 {
        return Err(bad(
            "Input byte[] should at least have 2 bytes for base64 bytes".into(),
        ));
    }
    // Let the decoder validate ordinary input during decoding. Strip only
    // complete padding units. Keep the Java diagnostic order on bad input.
    const ENGINE: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::RequireNone)
            .with_decode_allow_trailing_bits(true),
    );
    let unpadded = if bytes.len().is_multiple_of(4) {
        bytes
            .strip_suffix(b"==")
            .or_else(|| bytes.strip_suffix(b"="))
            .unwrap_or(bytes)
    } else {
        bytes
    };
    if let Ok(decoded) = ENGINE.decode(unpadded) {
        return Ok(decoded);
    }
    let mut end = bytes.len();
    for (i, &c) in bytes.iter().enumerate() {
        if c == b'=' {
            end = i;
            let padding = match i % 4 {
                2 if bytes.get(i + 1) == Some(&b'=') => 2,
                3 => 1,
                1 => return Err(bad("Last unit does not have enough valid bits".into())),
                _ => return Err(wrong()),
            };
            if i + padding != bytes.len() {
                return Err(bad(format!(
                    "Input byte array has incorrect ending byte at {}",
                    i + padding
                )));
            }
            break;
        }
        if !c.is_ascii_alphanumeric() && !matches!(c, b'+' | b'/') {
            let hex = if c >= 128 {
                format!("-{:x}", 256 - u16::from(c))
            } else {
                format!("{c:x}")
            };
            return Err(bad(format!("Illegal base64 character {hex}")));
        }
    }
    if end % 4 == 1 {
        return Err(bad("Last unit does not have enough valid bits".into()));
    }
    Err(wrong())
}

/// The nested HtsgetResponse.Block value. Header fields are read-only and
/// missing headers are distinguished from an explicitly empty object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HtsgetBlock {
    uri: String,
    headers: Option<BTreeMap<String, String>>,
    data_class: Option<HtsgetClass>,
}
impl HtsgetBlock {
    pub fn new(
        uri: impl Into<String>,
        headers: Option<BTreeMap<String, String>>,
        dataClass: Option<HtsgetClass>,
    ) -> Result<Self> {
        let uri = uri.into();
        check_uri(&uri).map_err(HtsgetResponseError::UriSyntax)?;
        Ok(Self {
            uri,
            headers,
            data_class: dataClass,
        })
    }
    pub fn getUri(&self) -> &str {
        &self.uri
    }
    pub fn getHeaders(&self) -> Result<&BTreeMap<String, String>> {
        self.headers.as_ref().ok_or_else(|| {
            HtsgetResponseError::NullPointer(Some(
                "Cannot invoke \"Object.getClass()\" because \"m\" is null".into(),
            ))
        })
    }
    pub fn getDataClass(&self) -> Option<HtsgetClass> {
        self.data_class
    }
    pub fn getData(&self) -> Result<Box<dyn Read + Send>> {
        self.getDataWithTransport(&NativeHttpTransport)
    }
    pub fn getDataWithTransport(
        &self,
        transport: &dyn HttpTransport,
    ) -> Result<Box<dyn Read + Send>> {
        Ok(Box::new(self.open(transport)?))
    }
    fn open(&self, transport: &dyn HttpTransport) -> Result<BlockInput> {
        let scheme = self
            .uri
            .split_once(':')
            .filter(|(s, _)| !s.contains(['/', '?', '#']))
            .map(|(s, _)| s);
        match scheme {
            Some("data") => {
                let (_, encoded) = self.uri.rsplit_once(";base64,").ok_or_else(|| {
                    HtsgetResponseError::malformed(format!(
                        "data URI must be base64 encoded: {}",
                        self.uri
                    ))
                })?;
                Ok(BlockInput::Inline(Cursor::new(decode_base64(encoded)?)))
            }
            Some("http" | "https") => {
                let headers=self.headers.as_ref().ok_or_else(||HtsgetResponseError::NullPointer(Some(
                    "Cannot invoke \"java.util.Map.forEach(java.util.function.BiConsumer)\" because \"this.headers\" is null".into()
                )))?;
                let mut request = HttpRequest::new(HttpMethod::Get, &self.uri);
                request.headers = headers
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let input = transport
                    .execute(request)
                    .and_then(|r| r.intoInputStream(&self.uri))
                    .map_err(|cause| {
                        HtsgetResponseError::Io(RuntimeIOException::withMessageAndCause(
                            "Could not retrieve data from block",
                            cause,
                        ))
                    })?;
                Ok(BlockInput::Http(input))
            }
            Some(s) => Err(HtsgetResponseError::malformed(format!(
                "Unrecognized URI scheme in data block: {s}"
            ))),
            None => Err(HtsgetResponseError::NullPointer(Some(
                "Cannot invoke \"String.hashCode()\" because \"<local1>\" is null".into(),
            ))),
        }
    }
    pub fn parse(blockJson: &Map<String, Value>) -> Result<Self> {
        let uri = opt_string(blockJson, "url").ok_or_else(|| {
            let prefix = compact(blockJson)
                .encode_utf16()
                .take(100)
                .collect::<Vec<_>>();
            HtsgetResponseError::malformed(format!(
                "No URI found in Htsget data block: {}",
                String::from_utf16_lossy(&prefix)
            ))
        })?;
        check_uri(&uri).map_err(|reason| {
            HtsgetResponseError::Malformed(Malformed::withMessageAndCause(
                format!("Could not parse URI in Htsget data block: {uri}"),
                HtsgetResponseError::UriSyntax(reason),
            ))
        })?;
        let data_class = opt_string(blockJson, "class")
            .map(|s| HtsgetClass::valueOf(&s.to_lowercase()))
            .transpose()
            .map_err(HtsgetResponseError::IllegalArgument)?;
        let headers = if let Some(h) = blockJson.get("headers").and_then(Value::as_object) {
            let mut result = BTreeMap::new();
            for (key, v) in h {
                if v.is_null() {
                    return Err(HtsgetResponseError::NullPointer(Some("Cannot invoke \"Object.toString()\" because the return value of \"java.util.Map$Entry.getValue()\" is null".into())));
                }
                result.insert(key.clone(), map_text(v));
            }
            Some(result)
        } else {
            None
        };
        Ok(Self {
            uri,
            headers,
            data_class,
        })
    }
    pub fn parseString(raw: &str) -> Result<Self> {
        Self::parse(&parse_object(raw)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HtsgetResponse {
    format: Option<HtsgetFormat>,
    blocks: Vec<HtsgetBlock>,
    md5: Option<String>,
}
impl HtsgetResponse {
    pub fn new(format: Option<HtsgetFormat>, blocks: Vec<HtsgetBlock>, md5: Option<&str>) -> Self {
        Self {
            format,
            blocks,
            md5: md5.map(str::to_owned),
        }
    }
    pub fn getFormat(&self) -> Option<HtsgetFormat> {
        self.format
    }
    pub fn getBlocks(&self) -> &[HtsgetBlock] {
        &self.blocks
    }
    pub fn getMd5(&self) -> Option<&str> {
        self.md5.as_deref()
    }
    pub fn parse(raw: &str) -> Result<Self> {
        let object = parse_object(raw)?;
        let htsget = object
            .get("htsget")
            .and_then(Value::as_object)
            .ok_or_else(|| HtsgetResponseError::malformed("No htsget key found in response"))?;
        let md5 = opt_string(htsget, "md5");
        let format = opt_string(htsget, "format");
        let urls = htsget
            .get("urls")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                HtsgetResponseError::malformed("No urls field found in Htsget Response")
            })?;
        let mut blocks = Vec::with_capacity(urls.len());
        for (index, item) in urls.iter().enumerate() {
            let object = item.as_object().ok_or_else(|| {
                let value = match item {
                    Value::Null => "class org.json.JSONObject$Null : null".into(),
                    Value::String(s) => format!("class java.lang.String : {s}"),
                    Value::Bool(v) => format!("class java.lang.Boolean : {v}"),
                    Value::Number(n) => {
                        let class = if n.as_i64().is_some_and(|n| i32::try_from(n).is_ok()) {
                            "java.lang.Integer"
                        } else if n.is_i64() {
                            "java.lang.Long"
                        } else {
                            "java.math.BigDecimal"
                        };
                        format!("class {class} : {n}")
                    }
                    _ => "class org.json.JSONArray".into(),
                };
                HtsgetResponseError::Json(format!(
                    "JSONArray[{index}] is not a JSONObject ({value})."
                ))
            })?;
            blocks.push(HtsgetBlock::parse(object)?);
        }
        // Upstream parses every block before coercing the requested format.
        let format = format
            .map(|s| HtsgetFormat::valueOf(&s.to_uppercase()))
            .transpose()
            .map_err(HtsgetResponseError::IllegalArgument)?;
        Ok(Self {
            format,
            blocks,
            md5,
        })
    }

    /// SequenceInputStream opens its first element at construction and each
    /// subsequent element only after the previous one reaches EOF.
    pub fn getDataStream(&self) -> Result<HtsgetDataStream<'_>> {
        self.getDataStreamWithTransport(Arc::new(NativeHttpTransport))
    }
    pub fn getDataStreamWithTransport(
        &self,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<HtsgetDataStream<'_>> {
        HtsgetDataStream::new(Cow::Borrowed(&self.blocks), transport)
    }
    /// Transfer block metadata to a long-lived reader without copying payloads.
    pub fn intoDataStreamWithTransport(
        self,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<HtsgetDataStream<'static>> {
        HtsgetDataStream::new(Cow::Owned(self.blocks), transport)
    }
}

enum BlockInput {
    Inline(Cursor<Vec<u8>>),
    Http(Box<dyn Read + Send>),
    ClosedHttp,
}
impl Read for BlockInput {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Inline(i) => i.read(dst),
            Self::Http(i) => i.read(dst),
            Self::ClosedHttp => Err(io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed")),
        }
    }
}

pub struct HtsgetDataStream<'a> {
    blocks: Cow<'a, [HtsgetBlock]>,
    index: usize,
    transport: Arc<dyn HttpTransport>,
    current: Option<BlockInput>,
}
impl<'a> HtsgetDataStream<'a> {
    fn new(blocks: Cow<'a, [HtsgetBlock]>, transport: Arc<dyn HttpTransport>) -> Result<Self> {
        let mut stream = Self {
            blocks,
            index: 0,
            transport,
            current: None,
        };
        stream.advance()?;
        Ok(stream)
    }
    fn hasMoreElements(&self) -> bool {
        self.index < self.blocks.len()
    }

    fn nextElement(&mut self) -> Result<BlockInput> {
        let block = &self.blocks[self.index];
        // Enumeration.nextElement consumes the entry even if getData fails.
        self.index += 1;
        block.open(self.transport.as_ref())
    }

    fn advance(&mut self) -> Result<()> {
        // SequenceInputStream closes the old input before requesting the
        // next one but replaces it only after a successful open. Closing a
        // ByteArrayInputStream leaves its cursor usable. HTTP closes the body.
        if matches!(self.current, Some(BlockInput::Http(_))) {
            self.current = Some(BlockInput::ClosedHttp);
        }
        self.current = if self.hasMoreElements() {
            Some(self.nextElement()?)
        } else {
            None
        };
        Ok(())
    }
    /// Network readers provide no byte availability estimate through Read.
    pub fn available(&self) -> usize {
        match self.current.as_ref() {
            Some(BlockInput::Inline(s)) => s.get_ref().len().saturating_sub(s.position() as usize),
            _ => 0,
        }
    }
    pub fn readBuffer(&mut self, dst: &mut [u8]) -> Result<i32> {
        while let Some(cursor) = self.current.as_mut() {
            if dst.is_empty() {
                return Ok(0);
            }
            let n = cursor
                .read(dst)
                .map_err(|e| HtsgetResponseError::Io(RuntimeIOException::withCause(e)))?;
            if n > 0 {
                return Ok(n as i32);
            }
            self.advance()?;
        }
        Ok(-1)
    }
    pub fn readByte(&mut self) -> Result<i32> {
        let mut b = [0];
        if self.readBuffer(&mut b)? < 0 {
            Ok(-1)
        } else {
            Ok(i32::from(b[0]))
        }
    }
    pub fn close(&mut self) -> Result<()> {
        while self.current.is_some() {
            self.advance()?;
        }
        Ok(())
    }
}
impl Read for HtsgetDataStream<'_> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        self.readBuffer(dst)
            .map(|n| n.max(0) as usize)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}
