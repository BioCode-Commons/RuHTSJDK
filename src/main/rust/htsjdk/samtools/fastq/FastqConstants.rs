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
//! Markers and filename suffixes from HTSJDK 5.0.0.
#![allow(non_snake_case, non_camel_case_types)]

use std::path::Path;

pub struct FastqConstants;

impl FastqConstants {
    pub const SEQUENCE_HEADER: &'static str = "@";
    pub const QUALITY_HEADER: &'static str = "+";
    pub const FIRST_OF_PAIR: &'static str = "/1";
    pub const SECOND_OF_PAIR: &'static str = "/2";

    /// IOUtil's case-sensitive gzip dispatch for FASTQ filenames.
    pub(super) fn hasGzipFileExtension(file: &Path) -> bool {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        [".gz", ".gzip", ".bfq"]
            .iter()
            .any(|&ext| name.ends_with(ext))
    }
}

/// Rust counterpart of the nested FastqConstants.FastqExtensions enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FastqExtensions {
    FASTQ,
    FASTQ_GZ,
    FQ,
    FQ_GZ,
    BFQ,
}

impl FastqExtensions {
    pub const fn getExtension(self) -> &'static str {
        match self {
            Self::FASTQ => ".fastq",
            Self::FASTQ_GZ => ".fastq.gz",
            Self::FQ => ".fq",
            Self::FQ_GZ => ".fq.gz",
            Self::BFQ => ".bfq",
        }
    }
}
