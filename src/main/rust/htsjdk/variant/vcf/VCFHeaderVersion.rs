/*
 * Copyright (c) 2012 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! HTSJDK's version-line parser and chronological VCF version identifiers.
#![allow(non_snake_case, non_camel_case_types)]
use crate::htsjdk::tribble::TribbleException;
use std::{error::Error, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum VCFHeaderVersion {
    VCF3_2,
    VCF3_3,
    VCF4_0,
    VCF4_1,
    VCF4_2,
    VCF4_3,
    /// Recognized for optimistic reading. Recognition alone does not
    /// guarantee that a codec can process all VCF 4.4 features.
    VCF4_4,
}
#[derive(Debug)]
pub enum VCFHeaderVersionError {
    InvalidHeader(TribbleException),
    StringIndexOutOfBounds(String),
}
impl VCFHeaderVersionError {
    pub fn getClassName(&self) -> &'static str {
        match self {
            Self::InvalidHeader(e) => e.getClassName(),
            Self::StringIndexOutOfBounds(_) => "java.lang.StringIndexOutOfBoundsException",
        }
    }
    pub fn getMessage(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for VCFHeaderVersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHeader(e) => fmt::Display::fmt(e, f),
            Self::StringIndexOutOfBounds(message) => f.write_str(message),
        }
    }
}
impl Error for VCFHeaderVersionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidHeader(e) => Some(e),
            Self::StringIndexOutOfBounds(_) => None,
        }
    }
}

impl VCFHeaderVersion {
    pub const fn values() -> [Self; 7] {
        [
            Self::VCF3_2,
            Self::VCF3_3,
            Self::VCF4_0,
            Self::VCF4_1,
            Self::VCF4_2,
            Self::VCF4_3,
            Self::VCF4_4,
        ]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::VCF3_2 => "VCF3_2",
            Self::VCF3_3 => "VCF3_3",
            Self::VCF4_0 => "VCF4_0",
            Self::VCF4_1 => "VCF4_1",
            Self::VCF4_2 => "VCF4_2",
            Self::VCF4_3 => "VCF4_3",
            Self::VCF4_4 => "VCF4_4",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|v| v.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.variant.vcf.VCFHeaderVersion.{name}"))
    }
    fn clean(s: &str) -> &str {
        s.trim_matches(|c: char| c <= ' ')
    }
    pub fn toHeaderVersion(version: &str) -> Option<Self> {
        let version = Self::clean(version);
        Self::values()
            .into_iter()
            .find(|v| v.getVersionString() == version)
    }
    pub fn isVersionString(version: &str) -> bool {
        Self::toHeaderVersion(version).is_some()
    }
    pub fn isFormatString(format: &str) -> bool {
        let format = Self::clean(format);
        Self::values()
            .into_iter()
            .any(|v| v.getFormatString() == format)
    }
    pub fn getHeaderVersion(versionLine: &str) -> Result<Self, VCFHeaderVersionError> {
        let invalid = || {
            VCFHeaderVersionError::InvalidHeader(TribbleException::invalidHeader(&format!(
                "{versionLine} is not a valid VCF version line"
            )))
        };
        // Java split("=") drops every trailing empty field.
        let Some((key, version)) = versionLine.trim_end_matches('=').split_once('=') else {
            return Err(invalid());
        };
        if version.contains('=') {
            return Err(invalid());
        }
        // Upstream discards two UTF-16 units without checking for "##".
        // A split surrogate cannot start either of the ASCII format names.
        let mut chars = key.chars();
        let mut units = 0;
        while units < 2 {
            let Some(c) = chars.next() else {
                return Err(VCFHeaderVersionError::StringIndexOutOfBounds(format!(
                    "begin 2, end {units}, length {units}"
                )));
            };
            units += c.len_utf16();
        }
        if units != 2 || !Self::isFormatString(chars.as_str()) {
            return Err(invalid());
        }
        Self::toHeaderVersion(version).ok_or_else(|| {
            VCFHeaderVersionError::InvalidHeader(TribbleException::invalidHeader(&format!(
                "{version} is not a supported version"
            )))
        })
    }
    pub const fn isAtLeastAsRecentAs(self, target: Self) -> bool {
        self.ordinal() >= target.ordinal()
    }
    pub const fn getVersionString(self) -> &'static str {
        match self {
            // The spelling of VCRv3.2 is intentional in HTSJDK 5.
            Self::VCF3_2 => "VCRv3.2",
            Self::VCF3_3 => "VCFv3.3",
            Self::VCF4_0 => "VCFv4.0",
            Self::VCF4_1 => "VCFv4.1",
            Self::VCF4_2 => "VCFv4.2",
            Self::VCF4_3 => "VCFv4.3",
            Self::VCF4_4 => "VCFv4.4",
        }
    }
    pub const fn getFormatString(self) -> &'static str {
        match self {
            Self::VCF3_2 => "format",
            _ => "fileformat",
        }
    }
}
impl fmt::Display for VCFHeaderVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
