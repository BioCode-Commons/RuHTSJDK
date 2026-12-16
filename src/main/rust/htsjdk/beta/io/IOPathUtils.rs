//! Local path and text utilities. File input normalizes LF, CRLF and CR,
//! appending one LF to each logical line. Temporary paths use the native
//! DeleteOnExitPathHook registry and require its shutdown guard for cleanup.
//! Extension replacement targets ordinary literal file extensions.
#![allow(non_snake_case)]
use super::bundle::BundleResourceError as Error;
use crate::htsjdk::{
    io::{HtsPath, IOPath},
    samtools::util::IOUtil,
};
use std::{
    fs,
    io::{BufWriter, Write},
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
        let bytes = fs::read(path.toPath()?).map_err(|e| {
            Error::io(
                format!("Failed to read from: {}", path.getRawInputString()),
                e,
            )
        })?;
        let raw = String::from_utf8(bytes).map_err(|error| {
            let cause = error.utf8_error();
            let bad = cause
                .error_len()
                .unwrap_or_else(|| error.as_bytes().len() - cause.valid_up_to());
            Error::new(
                "java.io.UncheckedIOException",
                format!("java.nio.charset.MalformedInputException: Input length = {bad}"),
            )
        })?;
        let mut text = raw.replace("\r\n", "\n").replace('\r', "\n");
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        Ok(text)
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
        Self::replaceExtensionWith(path, new_extension, |raw| Ok(HtsPath::new(raw)?))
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
        let local = path.toPath()?;
        let name = Self::filename(local)?;
        let extension = Self::replacement(&Self::extension(new_extension), old)?;
        let updated = name
            .strip_suffix(old)
            .map_or_else(|| name.to_owned(), |stem| format!("{stem}{extension}"));
        make(&Self::sibling(local, &updated)?)
    }
    pub fn appendExtension(path: &dyn IOPath, extension: &str) -> Result<HtsPath> {
        Self::appendExtensionWith(path, extension, |raw| Ok(HtsPath::new(raw)?))
    }
    pub fn appendExtensionWith<T: IOPath>(
        path: &dyn IOPath,
        extension: &str,
        make: impl FnOnce(&str) -> Result<T>,
    ) -> Result<T> {
        let local = path.toPath()?;
        let name = Self::filename(local)?;
        let updated = format!("{name}{}", Self::extension(extension));
        make(&Self::sibling(local, &updated)?)
    }
    fn extension(s: &str) -> String {
        if s.starts_with('.') {
            s.into()
        } else {
            format!(".{s}")
        }
    }
    fn filename(path: &Path) -> Result<&str> {
        path.file_name().and_then(|s|s.to_str()).ok_or_else(||Error::new("java.lang.NullPointerException","Cannot invoke \"java.nio.file.Path.toString()\" because the return value of \"java.nio.file.Path.getFileName()\" is null"))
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
