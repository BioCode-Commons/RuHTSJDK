//! Local and provider-backed path utilities. Input normalizes LF, CRLF and CR,
//! appending one LF to each logical line. Temporary paths use the native
//! DeleteOnExitPathHook registry and require its shutdown guard for cleanup.
//! Extension replacement targets ordinary literal file extensions.
#![allow(non_snake_case)]
use super::bundle::BundleResourceError as Error;
use crate::htsjdk::{
    io::{HtsPath, IOPath},
    samtools::{
        seekablestream::SeekableStream,
        util::{HttpError, IOUtil},
    },
};
use java_behavior::stream_buffering::{read_lines, Available, LinesError, NoneAvailable};
use std::{
    error::Error as _,
    fs,
    io::{self, BufWriter, Read, Write},
    path::Path,
};
type Result<T> = std::result::Result<T, Error>;

/// `Files.newInputStream` of a file system provider.
struct ProviderStream<'a>(&'a mut dyn SeekableStream);
impl Read for ProviderStream<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self.0.readChannel(out)? {
            -1 => Ok(0),
            n if n > 0 && n as usize <= out.len() => Ok(n as usize),
            n if n > 0 => Err(io::Error::other("Read count exceeds buffer capacity")),
            _ => Err(io::Error::other(
                "Underlying input stream returned zero bytes",
            )),
        }
    }
}
impl Available for ProviderStream<'_> {
    fn available(&mut self) -> io::Result<usize> {
        let left = self.0.length()?.saturating_sub(self.0.position()?);
        Ok(left.clamp(0, i32::MAX.into()) as usize)
    }
}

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
        let absolute = IOUtil::absolutePath(file)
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
        let text = if path.getScheme().eq_ignore_ascii_case("file") {
            let file = fs::File::open(location).map_err(failure)?;
            Self::lines(NoneAvailable(file))?
        } else if let Some(provider) = path.openProviderStream() {
            let mut channel = provider.map_err(failure)?;
            let result = Self::lines(ProviderStream(&mut *channel));
            let close = channel.close();
            let text = result?;
            close.map_err(failure)?;
            text
        } else {
            let input = path.getInputStream().map_err(|e| {
                // Files.lines wraps failure to open the provider directly
                // as an HtsjdkIOException. Preserve provider-specific
                // unchecked errors such as unsupported read operations.
                if let Some(cause) = e.source().and_then(|e| e.downcast_ref::<io::Error>()) {
                    failure(io::Error::new(cause.kind(), e))
                } else {
                    Error::from(e)
                }
            })?;
            Self::lines(NoneAvailable(input))?
        };
        Ok(text)
    }
    /// The lines of `Files.lines`, each with one LF.
    fn lines(mut source: impl Available) -> Result<String> {
        let mut text = String::new();
        let result = read_lines(&mut source, |line| {
            text.push_str(line);
            text.push('\n');
        });
        match result {
            Ok(()) => Ok(text),
            Err(LinesError::Io(cause)) => Err(Self::read_failure(cause)),
            Err(LinesError::Malformed { length }) => {
                let cause = Error::new(
                    "java.nio.charset.MalformedInputException",
                    format!("Input length = {length}"),
                );
                Err(Error::unchecked_io(cause.className(), cause))
            }
        }
    }
    fn read_failure(error: io::Error) -> Error {
        match error.downcast::<HttpError>() {
            Ok(cause) => Error::unchecked_io(cause.className(), cause),
            Err(cause) => Error::unchecked_io("java.io.IOException", cause),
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
        let absolute = IOUtil::absolutePath(next)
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
