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
//! Validation records and histogram categories from HTSJDK 5.0.0.
//! Rust uses an explicit error type and Option for each nullable string.
#![allow(non_snake_case, non_camel_case_types)]

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

macro_rules! validation_enum {
    ($enum:ident { $($name:ident),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $enum {
            $($name),+
        }

        impl $enum {
            pub const fn values() -> &'static [Self] {
                &[$(Self::$name),+]
            }

            pub const fn ordinal(self) -> i32 {
                self as i32
            }

            pub const fn name(self) -> &'static str {
                match self { $(Self::$name => stringify!($name)),+ }
            }

            pub fn valueOf(name: &str) -> Result<Self, String> {
                match name {
                    $(stringify!($name) => Ok(Self::$name),)+
                    _ => Err(format!(
                        "No enum constant htsjdk.samtools.SAMValidationError.{}.{name}",
                        stringify!($enum)
                    )),
                }
            }
        }

        impl fmt::Display for $enum {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}

validation_enum!(Severity { WARNING, ERROR });

macro_rules! validation_types {
    ($($name:ident => $severity:ident),+ $(,)?) => {
        validation_enum!(Type { $($name),+ });

        impl Type {
            /// Access the Java Type.severity field.
            pub const fn severity(self) -> Severity {
                match self { $(Self::$name => Severity::$severity),+ }
            }

            pub fn getHistogramString(self) -> String {
                format!("{}:{}", self.severity(), self)
            }
        }
    };
}

// Keep the declaration order. It defines the stable enumeration ordinals.
validation_types! {
    INVALID_QUALITY_FORMAT => WARNING,
    INVALID_FLAG_PROPER_PAIR => ERROR,
    INVALID_FLAG_MATE_UNMAPPED => ERROR,
    MISMATCH_FLAG_MATE_UNMAPPED => ERROR,
    INVALID_FLAG_MATE_NEG_STRAND => ERROR,
    MISMATCH_FLAG_MATE_NEG_STRAND => ERROR,
    INVALID_FLAG_FIRST_OF_PAIR => ERROR,
    INVALID_FLAG_SECOND_OF_PAIR => ERROR,
    PAIRED_READ_NOT_MARKED_AS_FIRST_OR_SECOND => WARNING,
    INVALID_FLAG_NOT_PRIM_ALIGNMENT => ERROR,
    INVALID_FLAG_SUPPLEMENTARY_ALIGNMENT => ERROR,
    INVALID_FLAG_READ_UNMAPPED => ERROR,
    INVALID_INSERT_SIZE => ERROR,
    INVALID_MAPPING_QUALITY => ERROR,
    INVALID_CIGAR => ERROR,
    ADJACENT_INDEL_IN_CIGAR => WARNING,
    INVALID_MATE_REF_INDEX => ERROR,
    MISMATCH_MATE_REF_INDEX => ERROR,
    INVALID_REFERENCE_INDEX => ERROR,
    INVALID_ALIGNMENT_START => ERROR,
    MISMATCH_MATE_ALIGNMENT_START => ERROR,
    MATE_FIELD_MISMATCH => ERROR,
    INVALID_TAG_NM => ERROR,
    MISSING_TAG_NM => WARNING,
    MISSING_HEADER => ERROR,
    MISSING_SEQUENCE_DICTIONARY => ERROR,
    MISSING_READ_GROUP => ERROR,
    RECORD_OUT_OF_ORDER => ERROR,
    READ_GROUP_NOT_FOUND => ERROR,
    RECORD_MISSING_READ_GROUP => WARNING,
    INVALID_INDEXING_BIN => ERROR,
    MISSING_VERSION_NUMBER => ERROR,
    INVALID_VERSION_NUMBER => ERROR,
    TRUNCATED_FILE => ERROR,
    MISMATCH_READ_LENGTH_AND_QUALS_LENGTH => ERROR,
    EMPTY_READ => ERROR,
    CIGAR_MAPS_OFF_REFERENCE => ERROR,
    MISMATCH_READ_LENGTH_AND_E2_LENGTH => ERROR,
    MISMATCH_READ_LENGTH_AND_U2_LENGTH => ERROR,
    E2_BASE_EQUALS_PRIMARY_BASE => WARNING,
    BAM_FILE_MISSING_TERMINATOR_BLOCK => WARNING,
    UNRECOGNIZED_HEADER_TYPE => ERROR,
    POORLY_FORMATTED_HEADER_TAG => ERROR,
    HEADER_TAG_MULTIPLY_DEFINED => ERROR,
    HEADER_RECORD_MISSING_REQUIRED_TAG => ERROR,
    HEADER_TAG_NON_CONFORMING_VALUE => ERROR,
    INVALID_DATE_STRING => WARNING,
    TAG_VALUE_TOO_LARGE => ERROR,
    INVALID_INDEX_FILE_POINTER => ERROR,
    INVALID_PREDICTED_MEDIAN_INSERT_SIZE => ERROR,
    DUPLICATE_READ_GROUP_ID => ERROR,
    MISSING_PLATFORM_VALUE => ERROR,
    INVALID_PLATFORM_VALUE => ERROR,
    DUPLICATE_PROGRAM_GROUP_ID => ERROR,
    MATE_NOT_FOUND => ERROR,
    MATES_ARE_SAME_END => ERROR,
    MISMATCH_MATE_CIGAR_STRING => ERROR,
    MATE_CIGAR_STRING_INVALID_PRESENCE => ERROR,
    INVALID_UNPAIRED_MATE_REFERENCE => ERROR,
    INVALID_UNALIGNED_MATE_START => ERROR,
    MISMATCH_CIGAR_SEQ_LENGTH => ERROR,
    MISMATCH_SEQ_QUAL_LENGTH => ERROR,
    MISMATCH_FILE_SEQ_DICT => ERROR,
    QUALITY_NOT_STORED => WARNING,
    DUPLICATE_SAM_TAG => ERROR,
    CG_TAG_FOUND_IN_ATTRIBUTES => ERROR,
    REF_SEQ_TOO_LONG_FOR_BAI => WARNING,
    HEADER_TAG_INVALID_KEY => ERROR,
}

/// A single SAM validation diagnostic. A negative or zero record number
/// is retained but omitted when rendering the diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SAMValidationError {
    kind: Type,
    message: Option<Cow<'static, str>>,
    read_name: Option<Arc<str>>,
    record_number: i64,
    source: Option<String>,
}

impl SAMValidationError {
    #[allow(non_upper_case_globals)]
    pub const serialVersionUID: i64 = 1;

    pub fn new(kind: Type, message: Option<&str>, read_name: Option<&str>) -> Self {
        Self::withRecordNumber(kind, message, read_name, -1)
    }

    pub fn withRecordNumber(
        kind: Type,
        message: Option<&str>,
        read_name: Option<&str>,
        record_number: i64,
    ) -> Self {
        Self {
            kind,
            message: message.map(|s| Cow::Owned(s.to_owned())),
            read_name: read_name.map(Arc::from),
            record_number,
            source: None,
        }
    }

    /// Multiple diagnostics on one read can share both its name and constant messages.
    pub(super) fn forCigar(
        kind: Type,
        message: &'static str,
        read_name: Option<Arc<str>>,
        record_number: i64,
    ) -> Self {
        Self {
            kind,
            message: Some(Cow::Borrowed(message)),
            read_name,
            record_number,
            source: None,
        }
    }

    pub fn getType(&self) -> Type {
        self.kind
    }

    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn getReadName(&self) -> Option<&str> {
        self.read_name.as_deref()
    }

    pub fn getRecordNumber(&self) -> i64 {
        self.record_number
    }

    pub fn setRecordNumber(&mut self, record_number: i64) {
        self.record_number = record_number;
    }

    pub fn getSource(&self) -> Option<&str> {
        self.source.as_deref()
    }

    pub fn setSource(&mut self, source: Option<&str>) {
        self.source = source.map(str::to_owned);
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for SAMValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}::{}:", self.kind.severity(), self.kind)?;
        if let Some(source) = self.getSource() {
            write!(f, "File {source}, ")?;
        }
        if self.record_number > 0 {
            write!(f, "Record {}, ", self.record_number)?;
        }
        if let Some(name) = self.getReadName() {
            write!(f, "Read name {name}, ")?;
        }
        f.write_str(self.getMessage().unwrap_or("null"))
    }
}
