//! HTSJDK 5.0.0 resource identifiers and local byte streams.
//! URI strings retain their original escapes. Extension matching uses
//! the decoded hierarchical path, excluding authority, query and fragment.
#![allow(non_snake_case)]
use super::HtsPathError;
use crate::htsjdk::samtools::util::FileExtensions;
use std::{
    io::{Read, Write},
    path::Path,
};

pub trait IOPath {
    /// The URI's external form. Use getURIPath for the decoded path.
    fn getURI(&self) -> &str;
    fn getURIString(&self) -> &str {
        self.getURI()
    }
    fn getRawInputString(&self) -> &str;
    fn getScheme(&self) -> &str;
    fn getURIPath(&self) -> Option<&str>;
    fn hasFileSystemProvider(&self) -> bool;
    fn isPath(&self) -> bool;
    fn toPath(&self) -> Result<&Path, HtsPathError>;
    fn getToPathFailureReason(&self) -> String;

    fn getExtension(&self) -> Option<&str> {
        let (_, name) = self.getURIPath()?.rsplit_once('/')?;
        let dot = name.rfind('.')?;
        (dot + 1 < name.len()).then_some(&name[dot..])
    }
    fn hasExtension(&self, extension: &str) -> Result<bool, HtsPathError> {
        self.hasExtensionNullable(Some(extension))
    }
    fn hasExtensionNullable(&self, extension: Option<&str>) -> Result<bool, HtsPathError> {
        let ext = extension.ok_or_else(|| {
            HtsPathError::argument("Target extension must not be null cannot be null.")
        })?;
        if ext.encode_utf16().take(2).count() <= 1 {
            return Err(HtsPathError::argument(
                "Target extension must be length > 1",
            ));
        }
        if !ext.starts_with('.') {
            return Err(HtsPathError::argument(
                "Target extension must include the leading '.'",
            ));
        }
        Ok(self
            .getURIPath()
            .is_some_and(|s| s.to_lowercase().ends_with(&ext.to_lowercase())))
    }
    /// The upstream base name logic requires more than one UTF-16 code
    /// unit before the final dot. Opaque identifiers have no path.
    fn getBaseName(&self) -> Result<Option<&str>, HtsPathError> {
        let path = self.getURIPath().ok_or_else(|| {
            HtsPathError::null_pointer(
                "Cannot invoke \"String.lastIndexOf(String)\" because \"hierarchicalPath\" is null",
            )
        })?;
        let Some((_, name)) = path.rsplit_once('/') else {
            return Ok(None);
        };
        Ok(match name.rfind('.') {
            Some(dot) if name[..dot].encode_utf16().take(2).count() > 1 => Some(&name[..dot]),
            None if !name.is_empty() => Some(name),
            _ => None,
        })
    }
    fn isSam(&self) -> bool {
        self.hasExtension(FileExtensions::SAM).unwrap_or(false)
    }
    fn isBam(&self) -> bool {
        self.hasExtension(FileExtensions::BAM).unwrap_or(false)
    }
    fn isCram(&self) -> bool {
        self.hasExtension(FileExtensions::CRAM).unwrap_or(false)
    }
    fn isFasta(&self) -> bool {
        FileExtensions::FASTA
            .iter()
            .any(|ext| self.hasExtension(ext).unwrap_or(false))
    }
    /// Look up existence through the selected provider. None means the
    /// identifier does not expose a metadata transport.
    fn providerExists(&self) -> Option<bool> {
        None
    }

    /// Construct a related path without conferring remote access by default.
    fn providerSibling(&self, uri: &str) -> Result<super::HtsPath, HtsPathError> {
        super::HtsPath::new(uri)
    }

    /// A provider can supply its own seekable transport. None delegates to
    /// the standard file and legacy URL handling paths.
    fn openProviderStream(
        &self,
    ) -> Option<
        std::io::Result<Box<dyn crate::htsjdk::samtools::seekablestream::SeekableStream + Send>>,
    > {
        None
    }
    fn getInputStream(&self) -> Result<Box<dyn Read + Send>, HtsPathError>;
    fn getOutputStream(&self) -> Result<Box<dyn Write + Send>, HtsPathError>;
}
