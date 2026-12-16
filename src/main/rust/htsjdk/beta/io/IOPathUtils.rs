//! Local and provider-backed path utilities. Input normalizes LF, CRLF and CR,
//! appending one LF to each logical line. Temporary paths use the native
//! DeleteOnExitPathHook registry and require its shutdown guard for cleanup.
//! Extension replacement targets ordinary literal file extensions.
#![allow(non_snake_case)]
use super::bundle::BundleResourceError as Error;
use crate::htsjdk::{
    io::{HtsPath, IOPath},
    samtools::util::{HttpError, IOUtil},
};
use std::{
    error::Error as _,
    fs,
    io::{self, BufWriter, Read, Write},
    path::Path,
};
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, Default)]
pub struct IOPathUtils;
impl IOPathUtils {
    pub fn createTempPath(prefix: &str, suffix: &str) -> Result<HtsPath> {
        Self::createTempPathIn(prefix, Some(suffix), std::env::temp_dir())
    }
    pub fn createTempPathIn(
        prefix: &str,
        suffix: Option<&str>,
        directory: impl AsRef<Path>,
    ) -> Result<HtsPath> {
        let file = IOUtil::newTempFileWithMinBytesFree(prefix, suffix, &[directory], 0)
            .map_err(|error| {
                if error.className() == "java.io.IOException" {
                    Error::new(
                        "htsjdk.beta.exception.HtsjdkIOException",
                        format!("java.io.IOException: {error}"),
                    )
                } else {
                    Error::new(error.className(), error.getMessage())
                }
            })?
            .ok_or_else(|| {
                Error::new(
                    "htsjdk.beta.exception.HtsjdkIOException",
                    "No temporary directory available",
                )
            })?;
        let absolute = std::path::absolute(file)
            .map_err(|e| Error::io("Could not resolve temporary path", e))?;
        Ok(HtsPath::new(&absolute.to_string_lossy())?)
    }
    pub fn getStringFromPath(path: &dyn IOPath) -> Result<String> {
        Self::read_text(path, "Failed to read from")
    }

    pub(crate) fn read_text(path: &dyn IOPath, message: &str) -> Result<String> {
        // A non-file provider's toPath() value is an identifier and must
        // never be interpreted as a filename relative to the local process.
        let location = path.toPath()?;
        let failure = |e| Error::io(format!("{message}: {}", path.getRawInputString()), e);
        let raw = if path.getScheme().eq_ignore_ascii_case("file") {
            let mut file = fs::File::open(location).map_err(failure)?;
            Self::read_utf8(&mut file, Read::read, |_| false)?
        } else if let Some(provider) = path.openProviderStream() {
            let mut channel = provider.map_err(failure)?;
            let result = Self::read_utf8(
                &mut channel,
                |stream, dest| match stream.readChannel(dest)? {
                    -1 => Ok(0),
                    n if n > 0 => Ok(n as usize),
                    _ => Err(io::Error::other(
                        "Underlying input stream returned zero bytes",
                    )),
                },
                |stream| {
                    // StreamDecoder treats an IOException in available() as
                    // "not ready". Successful provider metadata is cached.
                    let length = stream.length().unwrap_or(0);
                    length > 0 && stream.position().is_ok_and(|pos| pos < length)
                },
            );
            let close = channel.close();
            let text = result?;
            close.map_err(failure)?;
            text
        } else {
            let mut input = path.getInputStream().map_err(|e| {
                // Files.lines wraps failure to open the provider directly
                // as an HtsjdkIOException. Preserve provider-specific
                // unchecked errors such as unsupported read operations.
                if let Some(cause) = e.source().and_then(|e| e.downcast_ref::<io::Error>()) {
                    failure(io::Error::new(cause.kind(), e))
                } else {
                    Error::from(e)
                }
            })?;
            Self::read_utf8(&mut input, Read::read, |_| false)?
        };
        let mut text = raw.replace("\r\n", "\n").replace('\r', "\n");
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        Ok(text)
    }
    fn read_failure(error: io::Error) -> Error {
        match error.downcast::<HttpError>() {
            Ok(cause) => Error::unchecked_io(cause.className(), cause),
            Err(cause) => Error::unchecked_io("java.io.IOException", cause),
        }
    }

    /// Return the decoded prefix, leaving an unfinished sequence for the next
    /// refill. The JDK reports an encoded UTF-16 surrogate as one malformed
    /// sequence. Rust rejects it as soon as it sees the second byte.
    fn utf8_prefix(input: &[u8], eof: bool) -> Result<&str> {
        match std::str::from_utf8(input) {
            Ok(text) => Ok(text),
            Err(error) => {
                let (prefix, tail) = input.split_at(error.valid_up_to());
                let length = match tail {
                    [0xed, 0xa0..=0xbf] => None,
                    [0xed, 0xa0..=0xbf, 0x80..=0xbf, ..] => Some(3),
                    [0xed, 0xa0..=0xbf, _, ..] => Some(2),
                    _ => error.error_len(),
                };
                if let Some(n) = length.or_else(|| eof.then_some(tail.len())) {
                    let cause = Error::new(
                        "java.nio.charset.MalformedInputException",
                        format!("Input length = {n}"),
                    );
                    return Err(Error::unchecked_io(cause.className(), cause));
                }
                Ok(std::str::from_utf8(prefix).expect("prefix ends at Utf8Error::valid_up_to"))
            }
        }
    }

    /// Match the 8 KiB byte buffer and 8192 UTF-16 code units used by
    /// Files.lines. A malformed sequence aborts the read before any further
    /// readiness check or retry of a truncated response.
    fn read_utf8<R>(
        source: &mut R,
        mut read: impl FnMut(&mut R, &mut [u8]) -> io::Result<usize>,
        mut ready: impl FnMut(&mut R) -> bool,
    ) -> Result<String> {
        const CAPACITY: usize = 8192;
        let mut block = [0u8; CAPACITY];
        let mut carry = 0;
        let mut units = 0;
        let mut text = String::new();
        loop {
            let count = match read(source, &mut block[carry..]) {
                Ok(n) if n <= CAPACITY - carry => n,
                Ok(_) => {
                    return Err(Self::read_failure(io::Error::other(
                        "Read count exceeds buffer capacity",
                    )))
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(Self::read_failure(e)),
            };
            let end = carry + count;
            let prefix = Self::utf8_prefix(&block[..end], count == 0)?;
            if count == 0 {
                return Ok(text);
            }
            text.push_str(prefix);
            if prefix.is_ascii() {
                units = (units + prefix.len()) % CAPACITY;
            } else {
                for ch in prefix.chars() {
                    let width = ch.len_utf16();
                    // Decoder overflow never splits a supplementary character.
                    if units + width > CAPACITY {
                        units = 0;
                    }
                    units = (units + width) % CAPACITY;
                }
            }
            if units != 0 && !ready(source) {
                units = 0;
            }
            let consumed = prefix.len();
            carry = end - consumed;
            block.copy_within(consumed..end, 0);
        }
    }

    pub fn writeStringToPath(path: &dyn IOPath, contents: &str) -> Result<()> {
        let mut stream = BufWriter::new(path.getOutputStream()?);
        stream
            .write_all(contents.as_bytes())
            .and_then(|()| stream.flush())
            .map_err(|e| {
                Error::io(
                    format!("Failed to write to: {}", path.getRawInputString()),
                    e,
                )
            })
    }
    pub fn replaceExtension(path: &dyn IOPath, new_extension: &str) -> Result<HtsPath> {
        Self::replaceExtensionWith(path, new_extension, |raw| Self::sibling_path(path, raw))
    }
    pub fn replaceExtensionWith<T: IOPath>(
        path: &dyn IOPath,
        new_extension: &str,
        make: impl FnOnce(&str) -> Result<T>,
    ) -> Result<T> {
        let old = path.getExtension().ok_or_else(|| {
            Error::new(
                "java.lang.RuntimeException",
                format!(
                    "The original path has no extension to replace{}",
                    path.getURIString()
                ),
            )
        })?;
        let updated = Self::map_name(path, |name, remote| {
            // A Java extension pattern begins with a wildcard dot. For an
            // encoded dot, the last character of the escape can satisfy it.
            let stem = if remote {
                name.strip_suffix(old.strip_prefix('.').unwrap_or(old))
                    .and_then(|prefix| prefix.char_indices().next_back().map(|(i, _)| &name[..i]))
            } else {
                name.strip_suffix(old)
            };
            let Some(stem) = stem else {
                return Ok(name.to_owned());
            };
            let extension =
                Self::replacement(&Self::extension(new_extension), &name[stem.len()..])?;
            Ok(format!("{stem}{extension}"))
        })?;
        make(&updated)
    }
    pub fn appendExtension(path: &dyn IOPath, extension: &str) -> Result<HtsPath> {
        Self::appendExtensionWith(path, extension, |raw| Self::sibling_path(path, raw))
    }
    pub fn appendExtensionWith<T: IOPath>(
        path: &dyn IOPath,
        extension: &str,
        make: impl FnOnce(&str) -> Result<T>,
    ) -> Result<T> {
        let updated = Self::map_name(path, |name, _| {
            Ok(format!("{name}{}", Self::extension(extension)))
        })?;
        make(&updated)
    }

    fn http(path: &dyn IOPath) -> bool {
        path.getScheme().eq_ignore_ascii_case("http")
            || path.getScheme().eq_ignore_ascii_case("https")
    }

    // Keep URI metadata but never grant a transport implicitly. For an
    // explicitly enabled transport, use the overload taking a constructor.
    fn sibling_path(original: &dyn IOPath, raw: &str) -> Result<HtsPath> {
        if Self::http(original) {
            Ok(HtsPath::withHttpPathProvider(raw)?)
        } else {
            Ok(HtsPath::new(raw)?)
        }
    }

    fn map_name(
        path: &dyn IOPath,
        update: impl FnOnce(&str, bool) -> Result<String>,
    ) -> Result<String> {
        let location = path.toPath()?;
        if path.getScheme().eq_ignore_ascii_case("file") {
            let name = Self::filename(location)?;
            return Self::sibling(location, &update(name, false)?);
        }
        if !Self::http(path) {
            return Err(Error::new(
                "java.lang.UnsupportedOperationException",
                format!("No sibling resolver installed for {}", path.getScheme()),
            ));
        }
        // The HTTP filesystem returns the raw, escaped final component.
        // resolveSibling drops the query and fragment, but preserves earlier
        // escaped bytes and literal dot segments in the parent.
        let invalid = || {
            Error::new(
                "java.lang.IllegalArgumentException",
                "Cannot resolve against an invalid URI.",
            )
        };
        let raw = location.to_str().ok_or_else(invalid)?;
        let prefix = raw.split(['?', '#']).next().unwrap_or_default();
        let (_, rest) = prefix.split_once("://").ok_or_else(invalid)?;
        let start = rest.find('/').ok_or_else(Self::no_filename)?;
        if rest[start..].trim_end_matches('/').is_empty() {
            return Err(Self::no_filename());
        }
        let cut = prefix
            .trim_end_matches('/')
            .rfind('/')
            .ok_or_else(invalid)?
            + 1;
        let name = update(&prefix[cut..], true)?;
        let sibling = format!("{}{name}", &prefix[..cut]);
        HtsPath::withHttpPathProvider(&sibling).map_err(|_| invalid())?;
        Ok(sibling)
    }
    fn extension(s: &str) -> String {
        if s.starts_with('.') {
            s.into()
        } else {
            format!(".{s}")
        }
    }
    fn filename(path: &Path) -> Result<&str> {
        path.file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(Self::no_filename)
    }
    fn no_filename() -> Error {
        Error::new("java.lang.NullPointerException","Cannot invoke \"java.nio.file.Path.toString()\" because the return value of \"java.nio.file.Path.getFileName()\" is null")
    }
    fn sibling(path: &Path, new_name: &str) -> Result<String> {
        let next = path.with_file_name(new_name);
        let absolute = std::path::absolute(next)
            .map_err(|e| Error::io("Could not resolve sibling path", e))?;
        Ok(HtsPath::new(&absolute.to_string_lossy())?
            .getURIString()
            .to_owned())
    }
    // Java replaceAll interprets the replacement even when the extension
    // contains no groups. Group zero is the original matched suffix.
    fn replacement(text: &str, old: &str) -> Result<String> {
        let mut output = String::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' => output.push(chars.next().ok_or_else(|| {
                    Error::new(
                        "java.lang.IllegalArgumentException",
                        "character to be escaped is missing",
                    )
                })?),
                '$' => match chars.next() {
                    Some('0') => {
                        while chars.next_if_eq(&'0').is_some() {}
                        output.push_str(old);
                    }
                    Some(d @ '1'..='9') => {
                        return Err(Error::new(
                            "java.lang.IndexOutOfBoundsException",
                            format!("No group {d}"),
                        ))
                    }
                    Some(_) => {
                        return Err(Error::new(
                            "java.lang.IllegalArgumentException",
                            "Illegal group reference",
                        ))
                    }
                    None => {
                        return Err(Error::new(
                            "java.lang.IllegalArgumentException",
                            "Illegal group reference: group index is missing",
                        ))
                    }
                },
                _ => output.push(c),
            }
        }
        Ok(output)
    }
}
