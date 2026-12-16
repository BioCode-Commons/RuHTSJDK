/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! Span queries and metadata for indexed BAM files.
#![allow(non_snake_case)]

use super::{util::FileExtensions, BAMFileSpan, BAMIndexMetaData, SAMException};
use std::{fmt, io};

pub trait BAMIndex {
    fn getSpanOverlapping(
        &mut self,
        referenceIndex: i32,
        startPos: i32,
        endPos: i32,
    ) -> Result<Option<BAMFileSpan>, BAMIndexError>;
    fn getStartOfLastLinearBin(&mut self) -> Result<i64, BAMIndexError>;
    fn getMetaData(&mut self, reference: i32) -> Result<Option<BAMIndexMetaData>, BAMIndexError>;
    fn close(&mut self) -> Result<(), BAMIndexError>;
}

impl dyn BAMIndex + '_ {
    #[deprecated(note = "Use FileExtensions::BAI_INDEX")]
    #[allow(non_upper_case_globals)]
    pub const BAMIndexSuffix: &'static str = FileExtensions::BAI_INDEX;
    #[deprecated(note = "Use FileExtensions::BAI_INDEX")]
    pub const BAI_INDEX_SUFFIX: &'static str = FileExtensions::BAI_INDEX;
    #[deprecated(note = "Use FileExtensions::CSI")]
    pub const CSI_INDEX_SUFFIX: &'static str = FileExtensions::CSI;
}

#[derive(Debug)]
pub enum BAMIndexError {
    Sam(SAMException),
    Io(io::Error),
    Index(String),
    BitIndex(String),
    IllegalArgument(String),
    NegativeArraySize(i32),
    Unsupported,
}
impl BAMIndexError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Sam(e) => e.getClassName(),
            Self::Io(e)
                if e.get_ref()
                    .is_some_and(|source| source.is::<super::util::RuntimeEOFException>()) =>
            {
                "htsjdk.samtools.util.RuntimeEOFException"
            }
            Self::Io(e)
                if e.kind() == io::ErrorKind::UnexpectedEof
                    && e.to_string() == "BufferUnderflowException" =>
            {
                "java.nio.BufferUnderflowException"
            }
            Self::Io(e)
                if e.kind() == io::ErrorKind::InvalidInput
                    && e.to_string().starts_with("newPosition") =>
            {
                "java.lang.IllegalArgumentException"
            }
            Self::Io(_) => "htsjdk.samtools.util.RuntimeIOException",
            Self::Index(_) => "java.lang.ArrayIndexOutOfBoundsException",
            Self::BitIndex(_) => "java.lang.IndexOutOfBoundsException",
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::NegativeArraySize(_) => "java.lang.NegativeArraySizeException",
            Self::Unsupported => "java.lang.UnsupportedOperationException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Sam(e) => e.getMessage().map(str::to_owned),
            Self::Unsupported => None,
            Self::Io(_) if self.className() == "java.nio.BufferUnderflowException" => None,
            _ => Some(self.to_string()),
        }
    }
}
impl From<SAMException> for BAMIndexError {
    fn from(e: SAMException) -> Self {
        Self::Sam(e)
    }
}
impl From<io::Error> for BAMIndexError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl fmt::Display for BAMIndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sam(e) => fmt::Display::fmt(e, f),
            Self::Io(e) => fmt::Display::fmt(e, f),
            Self::Index(s) | Self::BitIndex(s) | Self::IllegalArgument(s) => f.write_str(s),
            Self::NegativeArraySize(n) => write!(f, "{n}"),
            Self::Unsupported => f.write_str(self.className()),
        }
    }
}
impl std::error::Error for BAMIndexError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Sam(e) => Some(e),
            _ => None,
        }
    }
}
