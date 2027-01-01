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

//! Tribble text, color, and input resource utilities. openInputStream returns
//! a local File for callers needing a native file handle. openResourceStream
//! also handles legacy HTTP, HTTPS and FTP identifiers through URLHelper.
//! Custom filesystem providers and the AWT color cache are not implemented.
#![allow(non_snake_case)]

use super::{RemoteURLHelper, URLHelper, URLHelperFactory, URLInputStream};
use crate::htsjdk::samtools::{
    seekablestream::SeekableStreamFactory,
    util::{FormatUtil, HttpError, JavaComparable, StringUtil},
};
use std::{
    fmt::Display,
    fs::File,
    io,
    path::PathBuf,
    sync::{Arc, OnceLock, RwLock},
};

type HelperFactory = Arc<dyn URLHelperFactory>;
fn helper_factory() -> &'static RwLock<HelperFactory> {
    static CURRENT: OnceLock<RwLock<HelperFactory>> = OnceLock::new();
    CURRENT.get_or_init(|| {
        fn remote(url: &str) -> Result<Box<dyn URLHelper>, HttpError> {
            Ok(Box::new(RemoteURLHelper::new(url)?))
        }
        RwLock::new(Arc::new(remote))
    })
}

/// An opaque sRGB value with java.awt.Color channel and packed RGB accessors.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Color([u8; 3]);

impl Color {
    pub const fn getRed(self) -> i32 {
        self.0[0] as i32
    }
    pub const fn getGreen(self) -> i32 {
        self.0[1] as i32
    }
    pub const fn getBlue(self) -> i32 {
        self.0[2] as i32
    }
    pub const fn getAlpha(self) -> i32 {
        255
    }
    pub const fn getRGB(self) -> i32 {
        i32::from_be_bytes([255, self.0[0], self.0[1], self.0[2]])
    }

    fn from_channels(channels: [i32; 3]) -> Result<Self, String> {
        let mut errors = String::new();
        for (name, value) in [" Red", " Green", " Blue"].into_iter().zip(channels) {
            if !(0..=255).contains(&value) {
                errors.push_str(name);
            }
        }
        if !errors.is_empty() {
            return Err(format!(
                "Color parameter outside of expected range:{errors}"
            ));
        }
        Ok(Self(channels.map(|c| c as u8)))
    }
}

// Integer.parseInt also accepts an ASCII sign at the start of a pair.
// Leave signs and all other ASCII validation to from_str_radix below.
#[cold]
fn normalize_hex(hex: &str) -> Option<[u8; 6]> {
    let mut bytes = [0; 6];
    let mut chars = hex.chars();
    for byte in &mut bytes {
        let c = chars.next()?;
        *byte = if c.is_ascii() {
            c as u8
        } else if c.is_numeric() || matches!(c, 'Ａ'..='Ｆ' | 'ａ'..='ｆ') {
            *b"0123456789abcdef".get(usize::from(StringUtil::fromHexDigit(c).ok()?))?
        } else {
            return None;
        };
    }
    chars.next().is_none().then_some(bytes)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ParsingUtils;

impl ParsingUtils {
    pub const fn new() -> Self {
        Self
    }

    /// Open a local file or file URI. For arbitrary URL input use openResourceStream.
    pub fn openInputStream(path: &str) -> io::Result<File> {
        File::open(local_path(path)?)
    }

    /// HTSJDK only invokes wrappers for custom filesystem providers.
    pub fn openInputStreamWithWrapper<F>(uri: &str, _wrapper: F) -> io::Result<File>
    where
        F: FnOnce(File) -> File,
    {
        Self::openInputStream(uri)
    }

    /// Open a file, file URI, or a legacy URL through the selected factory.
    pub fn openResourceStream(path: &str) -> io::Result<URLInputStream> {
        Self::openResourceStreamWithWrapper(path, std::convert::identity)
    }
    /// Local files and legacy URL providers both bypass channel wrappers.
    pub fn openResourceStreamWithWrapper<F>(uri: &str, wrapper: F) -> io::Result<URLInputStream>
    where
        F: FnOnce(File) -> File,
    {
        if Self::legacy_url(uri)? {
            return Self::getURLHelper(uri)
                .and_then(|helper| helper.openInputStream())
                .map_err(HttpError::intoIOError);
        }
        Self::openInputStreamWithWrapper(uri, wrapper).map(URLInputStream::new)
    }
    fn legacy_url(uri: &str) -> io::Result<bool> {
        if !SeekableStreamFactory::canBeHandledByLegacyUrlSupport(uri) {
            return Ok(false);
        }
        SeekableStreamFactory::isBeingHandledByLegacyUrlSupport(uri).map_err(io::Error::other)
    }
    pub fn resourceExists(resource: &str) -> io::Result<bool> {
        if Self::legacy_url(resource)? {
            return match Self::getURLHelper(resource).and_then(|helper| helper.exists()) {
                Ok(exists) => Ok(exists),
                Err(error) if error.className() == "java.net.MalformedURLException" => Ok(false),
                Err(error) => Err(error.intoIOError()),
            };
        }
        Ok(local_path(resource)?.exists())
    }
    pub fn getURLHelper(url: &str) -> Result<Box<dyn URLHelper>, HttpError> {
        Self::getURLHelperFactory().getHelper(url)
    }
    pub fn setURLHelperFactory(factory: HelperFactory) {
        let previous = std::mem::replace(
            &mut *helper_factory().write().unwrap_or_else(|e| e.into_inner()),
            factory,
        );
        drop(previous);
    }
    pub fn setURLHelperFactoryNullable(factory: Option<HelperFactory>) -> Result<(), HttpError> {
        let factory = factory.ok_or_else(|| {
            HttpError::new("java.lang.NullPointerException", "Null URLHelperFactory")
        })?;
        Self::setURLHelperFactory(factory);
        Ok(())
    }
    pub fn getURLHelperFactory() -> HelperFactory {
        helper_factory()
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Join a collection or an entire array in iteration order.
    pub fn join<T: Display>(separator: &str, objects: impl IntoIterator<Item = T>) -> String {
        StringUtil::join(separator, objects)
    }

    /// The array overload takes an inclusive start and an exclusive end.
    /// For reversed bounds Java still reads the element at start.
    pub fn joinRange<S: AsRef<str>>(
        separator: &str,
        strings: &[S],
        start: i32,
        end: i32,
    ) -> Result<String, String> {
        if start == end {
            return Ok(String::new());
        }
        let bounds = |index| format!("Index {index} out of bounds for length {}", strings.len());
        let first = strings.get(start as usize).ok_or_else(|| bounds(start))?;
        let mut joined = first.as_ref().to_owned();
        for index in start.saturating_add(1)..end {
            let item = strings.get(index as usize).ok_or_else(|| bounds(index))?;
            joined.push_str(separator);
            joined.push_str(item.as_ref());
        }
        Ok(joined)
    }

    pub fn sortList<T: JavaComparable + Clone>(items: &[T]) -> Vec<T> {
        let mut sorted = items.to_vec();
        sorted.sort_by(|left, right| left.javaCompareTo(right).cmp(&0));
        sorted
    }

    pub fn sortedString<K: JavaComparable + Display, V: Display>(
        entries: impl IntoIterator<Item = (K, V)>,
    ) -> String {
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort_by(|a, b| a.0.javaCompareTo(&b.0).cmp(&0));
        let pairs = entries.into_iter().map(|(k, v)| format!("{k}={v}"));
        format!("{{{}}}", Self::join(", ", pairs))
    }

    pub fn isSorted<T: JavaComparable>(items: impl IntoIterator<Item = T>) -> bool {
        let mut items = items.into_iter();
        let Some(mut prev) = items.next() else {
            return true;
        };
        for next in items {
            if prev.javaCompareTo(&next) > 0 {
                return false;
            }
            prev = next;
        }
        true
    }

    /// The list-returning overload preserves all empty fields.
    pub fn split(input: &str, delimiter: char) -> Vec<&str> {
        input.split(delimiter).collect()
    }

    pub fn splitInto<'a>(
        input: &'a str,
        tokens: &mut [&'a str],
        delimiter: char,
    ) -> Result<usize, String> {
        Self::splitIntoWithCondense(input, tokens, delimiter, false)
    }

    /// The array overload skips exactly one leading delimiter, and returns
    /// no tokens for a lone delimiter. Unused output slots stay untouched.
    #[inline]
    pub fn splitIntoWithCondense<'a>(
        input: &'a str,
        tokens: &mut [&'a str],
        delimiter: char,
        condense: bool,
    ) -> Result<usize, String> {
        let input = match input.strip_prefix(delimiter) {
            Some("") => return Ok(0),
            Some(rest) => rest,
            None => input,
        };
        if tokens.is_empty() {
            if !input.contains(delimiter) {
                return Err("Index 0 out of bounds for length 0".into());
            }
            return if condense {
                Err("Index -1 out of bounds for length 0".into())
            } else {
                Ok(0)
            };
        }
        let mut remaining = input;
        let max_tokens = tokens.len();
        for (i, slot) in tokens.iter_mut().enumerate() {
            if condense && i + 1 == max_tokens {
                *slot = remaining;
                return Ok(i + 1);
            }
            let Some((head, tail)) = remaining.split_once(delimiter) else {
                *slot = remaining;
                return Ok(i + 1);
            };
            *slot = head;
            remaining = tail;
        }
        Ok(max_tokens)
    }

    pub fn trim(text: &str, ch: char) -> &str {
        text.trim_matches(ch)
    }

    /// Split on tab or space, consuming spaces after each delimiter while
    /// preserving empty tab-separated cells. An initial delimiter causes
    /// Java to keep the entire input as a single field.
    pub fn splitWhitespace<'a>(input: &'a str, tokens: &mut [&'a str]) -> usize {
        let mut remaining = input;
        for (i, slot) in tokens.iter_mut().enumerate() {
            match remaining.find(['\t', ' ']) {
                Some(n) if n > 0 || i > 0 => {
                    *slot = &remaining[..n];
                    remaining = remaining[n + 1..].trim_start_matches(' ');
                }
                _ => {
                    *slot = remaining;
                    return i + 1;
                }
            }
        }
        tokens.len()
    }

    /// Parse a decimal triple, six hexadecimal digits after '#', or an
    /// HTML color symbol. Numeric conversion failures fall back to black.
    pub fn parseColor(value: &str) -> Result<Color, String> {
        if value.contains(',') {
            let mut fields = value.trim_end_matches(',').split_terminator(',');
            let mut channels = [0; 3];
            for (i, channel) in channels.iter_mut().enumerate() {
                let Some(token) = fields.next() else {
                    return Err(format!("Index {i} out of bounds for length {i}"));
                };
                // A bad token falls back to black. Skip formatting a parse
                // error for obvious non-digits on the Unicode path.
                let Some(number) = (if token.is_ascii() {
                    token.parse().ok()
                } else if token.chars().all(|c| c.is_ascii() || c.is_numeric()) {
                    FormatUtil::new().parseInt(token).ok()
                } else {
                    None
                }) else {
                    return Ok(Color::default());
                };
                *channel = number;
            }
            return Color::from_channels(channels);
        }
        let hex = if let Some(hex) = value.strip_prefix('#') {
            hex
        } else {
            match value.to_ascii_lowercase().as_str() {
                "white" => "FFFFFF",
                "silver" => "C0C0C0",
                "gray" => "808080",
                "black" => "000000",
                "red" => "FF0000",
                "maroon" => "800000",
                "yellow" => "FFFF00",
                "olive" => "808000",
                "lime" => "00FF00",
                "green" => "008000",
                "aqua" => "00FFFF",
                "teal" => "008080",
                "blue" => "0000FF",
                "navy" => "000080",
                "fuchsia" | "magenta" => "FF00FF",
                "purple" => "800080",
                "orange" => "FFA500",
                _ => return Ok(Color::default()),
            }
        };
        // Java parses pairs of UTF-16 code units with Integer.parseInt.
        // Keep the common ASCII path allocation-free. A supplementary
        // character can never form a valid digit in this overload.
        let normalized;
        let hex = if hex.is_ascii() {
            hex
        } else if let Some(text) = normalize_hex(hex) {
            normalized = text;
            std::str::from_utf8(&normalized).expect("ASCII hex digits")
        } else {
            return Ok(Color::default());
        };
        if hex.len() != 6 {
            return Ok(Color::default());
        }
        let mut channels = [0; 3];
        for (i, channel) in channels.iter_mut().enumerate() {
            let Ok(number) = i32::from_str_radix(&hex[i * 2..i * 2 + 2], 16) else {
                return Ok(Color::default());
            };
            *channel = number;
        }
        Color::from_channels(channels)
    }

    /// Java uses URL.getPath followed by literal replacement in the original
    /// string. An ordinary filesystem name receives the suffix verbatim.
    pub fn appendToPath(filepath: &str, extension: &str) -> String {
        if let Some((scheme, rest)) = filepath.split_once(':') {
            if matches!(
                scheme.to_ascii_lowercase().as_str(),
                "http" | "https" | "ftp" | "file" | "jar" | "jrt"
            ) {
                let path = rest.split(['?', '#']).next().unwrap_or_default();
                let path = if let Some(authority) = path.strip_prefix("//") {
                    authority.find('/').map_or("", |i| &authority[i..])
                } else {
                    path
                };
                return filepath.replace(path, &format!("{path}{extension}"));
            }
        }
        format!("{filepath}{extension}")
    }
}

pub(crate) fn local_path(resource: &str) -> io::Result<PathBuf> {
    let Some((scheme, rest)) = resource.split_once(':') else {
        return Ok(PathBuf::from(resource));
    };
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    if !is_scheme || (cfg!(windows) && scheme.len() == 1) {
        return Ok(PathBuf::from(resource));
    }
    if !scheme.eq_ignore_ascii_case("file") {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("No FileSystemProvider available to handle path: {resource}"),
        ));
    }
    let path = rest.strip_prefix("//").unwrap_or(rest);
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Invalid local file URI");
    if !path.starts_with('/') || path.contains(['?', '#']) {
        return Err(invalid());
    }
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut digit = || {
                bytes
                    .next()
                    .and_then(|c| char::from(c).to_digit(16))
                    .ok_or_else(invalid)
            };
            decoded.push((digit()? * 16 + digit()?) as u8);
        } else {
            decoded.push(b);
        }
    }
    if decoded.contains(&0) {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
    }
    #[cfg(not(unix))]
    {
        let decoded = String::from_utf8(decoded).map_err(|_| invalid())?;
        let path = if cfg!(windows) && decoded.as_bytes().get(2) == Some(&b':') {
            &decoded[1..]
        } else {
            &decoded
        };
        Ok(PathBuf::from(path))
    }
}
