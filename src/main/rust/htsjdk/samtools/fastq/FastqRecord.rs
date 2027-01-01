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
//! Native FASTQ fields. Clone replaces the copy constructor. Java object serialization is unavailable.
#![allow(non_snake_case)]

use super::FastqEncoder;
use std::io;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FastqRecord {
    readName: Option<String>,
    readString: Option<String>,
    qualityHeader: Option<String>,
    baseQualityString: Option<String>,
}

impl FastqRecord {
    /// Reuse owned line allocations while preserving the constructor's
    /// treatment of empty headers.
    pub(super) fn replaceLines(&mut self, name: &str, bases: &str, header: &str, qualities: &str) {
        fn assign(slot: &mut Option<String>, value: &str) {
            let buf = slot.get_or_insert_with(String::new);
            buf.clear();
            buf.push_str(value);
        }
        if name.is_empty() {
            self.readName = None;
        } else {
            assign(&mut self.readName, name);
        }
        assign(&mut self.readString, bases);
        if header.is_empty() {
            self.qualityHeader = None;
        } else {
            assign(&mut self.qualityHeader, header);
        }
        assign(&mut self.baseQualityString, qualities);
    }

    /// Names omit their leading markers. Only empty header fields normalize to None.
    /// Length checks belong to FastqReader. Quality decoding is deferred to getBaseQualities.
    pub fn new(
        readName: Option<&str>,
        readBases: Option<&str>,
        qualityHeader: Option<&str>,
        baseQualities: Option<&str>,
    ) -> Self {
        Self::fromStrings(
            readName.map(str::to_owned),
            readBases.map(str::to_owned),
            qualityHeader.map(str::to_owned),
            baseQualities.map(str::to_owned),
        )
    }

    pub(super) fn fromStrings(
        readName: Option<String>,
        readString: Option<String>,
        qualityHeader: Option<String>,
        baseQualityString: Option<String>,
    ) -> Self {
        Self {
            readName: readName.filter(|s| !s.is_empty()),
            readString,
            qualityHeader: qualityHeader.filter(|s| !s.is_empty()),
            baseQualityString,
        }
    }

    /// Byte-array overload. Bases use StringUtil's unsigned byte mapping.
    /// Each binary quality must be in 0..=93.
    pub fn fromBytes(
        readName: Option<&str>,
        readBases: Option<&[u8]>,
        qualityHeader: Option<&str>,
        baseQualities: Option<&[u8]>,
    ) -> io::Result<Self> {
        let qualities = baseQualities
            .map(|scores| {
                let mut text = String::with_capacity(scores.len());
                for &q in scores {
                    if q > 93 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("Cannot encode phred score: {q}"),
                        ));
                    }
                    text.push(char::from(33 + q));
                }
                Ok(text)
            })
            .transpose()?;
        Ok(Self::fromStrings(
            readName.map(str::to_owned),
            readBases.map(|bases| bases.iter().copied().map(char::from).collect()),
            qualityHeader.map(str::to_owned),
            qualities,
        ))
    }

    pub fn getReadName(&self) -> Option<&str> {
        self.readName.as_deref()
    }

    #[deprecated(note = "Use getReadName")]
    pub fn getReadHeader(&self) -> Option<&str> {
        self.getReadName()
    }

    pub fn getReadString(&self) -> Option<&str> {
        self.readString.as_deref()
    }

    /// Return the low byte of each UTF-16 unit as in StringUtil.stringToBytes.
    pub fn getReadBases(&self) -> Vec<u8> {
        let s = self.getReadString().unwrap_or_default();
        if s.is_ascii() {
            s.as_bytes().to_vec()
        } else {
            s.encode_utf16().map(|ch| ch as u8).collect()
        }
    }

    pub fn getBaseQualityString(&self) -> Option<&str> {
        self.baseQualityString.as_deref()
    }

    pub fn getBaseQualities(&self) -> io::Result<Vec<u8>> {
        let text = self.getBaseQualityString().unwrap_or_default();
        let mut scores = Vec::with_capacity(text.len());
        for ch in text.chars() {
            if !('!'..='~').contains(&ch) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Invalid fastq character: {ch}"),
                ));
            }
            scores.push(ch as u8 - 33);
        }
        Ok(scores)
    }

    pub(super) fn stringLength(s: &str) -> usize {
        if s.is_ascii() {
            s.len()
        } else {
            s.encode_utf16().count()
        }
    }

    pub fn getReadLength(&self) -> i32 {
        Self::stringLength(self.getReadString().unwrap_or_default()) as i32
    }

    #[deprecated(note = "Use getReadLength")]
    pub fn length(&self) -> i32 {
        self.getReadLength()
    }

    pub fn getBaseQualityHeader(&self) -> Option<&str> {
        self.qualityHeader.as_deref()
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    /// Java's String.hashCode composition, independent of Rust's Hash trait.
    pub fn hashCode(&self) -> i32 {
        let fields = [
            self.getBaseQualityHeader(),
            self.getBaseQualityString(),
            self.getReadName(),
            self.getReadString(),
        ];
        fields.into_iter().fold(1i32, |result, field| {
            let hash = field
                .unwrap_or_default()
                .encode_utf16()
                .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)));
            result.wrapping_mul(31).wrapping_add(hash)
        })
    }

    pub fn toFastQString(&self) -> String {
        FastqEncoder::encode(self)
    }

    pub fn toString(&self) -> String {
        self.toFastQString()
    }
}
