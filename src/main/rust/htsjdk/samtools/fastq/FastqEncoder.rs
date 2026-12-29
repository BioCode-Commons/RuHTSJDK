/*
 * The MIT License
 *
 * Copyright (c) 2016 Daniel Gomez-Sanchez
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
//! FASTQ text output and conversion to and from SAM records.
#![allow(non_snake_case)]

use super::{
    super::{SAMFileHeader, SAMRecord, SAMRecordError as Error, SAMTag, SAMTagValue, TextTagCodec},
    FastqConstants, FastqRecord,
};
use std::{fmt, io, sync::Arc};

type Customize = fn(&FastqRecord, &mut SAMRecord) -> Result<(), Error>;
pub struct FastqEncoder;

impl FastqEncoder {
    /// A record has three internal line breaks and no appended terminator.
    pub fn encode(record: &FastqRecord) -> String {
        record.to_string()
    }

    pub fn write<'a, W: io::Write + ?Sized>(
        out: &'a mut W,
        record: &FastqRecord,
    ) -> io::Result<&'a mut W> {
        write!(out, "{record}")?;
        Ok(out)
    }

    /// SAM overload of encode. The comment tag becomes the quality header.
    pub fn encodeSAM(record: &SAMRecord) -> Result<String, Error> {
        Ok(Self::encode(&Self::asFastqRecord(record)?))
    }

    pub fn asFastqRecord(record: &SAMRecord) -> Result<FastqRecord, Error> {
        let mut name = record.tryGetReadName()?.map(str::to_owned);
        if record.getReadPairedFlag() {
            let suffix = if record.getFirstOfPairFlag()? {
                Some(FastqConstants::FIRST_OF_PAIR)
            } else if record.getSecondOfPairFlag()? {
                Some(FastqConstants::SECOND_OF_PAIR)
            } else {
                None
            };
            if let Some(suffix) = suffix {
                name.get_or_insert_with(|| "null".to_owned())
                    .push_str(suffix);
            }
        }
        Ok(FastqRecord::fromStrings(
            name,
            Some(record.getReadString()?),
            record.getStringAttribute(SAMTag::CO)?.map(str::to_owned),
            record.getBaseQualityString()?,
        ))
    }

    pub fn asSAMRecord(
        record: &FastqRecord,
        header: impl Into<Option<Arc<SAMFileHeader>>>,
    ) -> Result<SAMRecord, Error> {
        Self::asSAMRecordWith(record, header, |_, _| Ok(()))
    }

    /// The callback runs last and may replace any field. Passing an Arc shares
    /// the caller's header across all records without cloning the dictionary.
    pub fn asSAMRecordWith(
        record: &FastqRecord,
        header: impl Into<Option<Arc<SAMFileHeader>>>,
        custom: impl FnOnce(&FastqRecord, &mut SAMRecord) -> Result<(), Error>,
    ) -> Result<SAMRecord, Error> {
        let mut sam = SAMRecord::new(header);
        sam.setReadUnmappedFlag(true);
        let header = record.getReadName().ok_or_else(|| {
            Error::NullPointer(
                "Cannot invoke \"String.indexOf(String)\" because \"fastqHeader\" is null"
                    .to_owned(),
            )
        })?;
        let mut name = header.split_once(' ').map_or(header, |(name, _)| name);
        while let Some(stem) = name
            .strip_suffix(FastqConstants::FIRST_OF_PAIR)
            .or_else(|| name.strip_suffix(FastqConstants::SECOND_OF_PAIR))
        {
            name = stem;
        }
        sam.setReadName(name);
        sam.setReadBases(record.getReadBases());
        sam.setBaseQualities(
            record
                .getBaseQualities()
                .map_err(|e| Error::IllegalArgument(e.to_string()))?,
        );
        custom(record, &mut sam)?;
        Ok(sam)
    }

    /// Store the quality header as a CO tag after replacing every tab with a space.
    pub const QUALITY_HEADER_TO_COMMENT_TAG: Customize = |fastq, sam| {
        let comment = fastq.getBaseQualityHeader().ok_or_else(|| Error::NullPointer(
            "Cannot invoke \"String.replaceAll(String, String)\" because the return value of \"htsjdk.samtools.fastq.FastqRecord.getBaseQualityHeader()\" is null".to_owned(),
        ))?;
        sam.setAttribute(SAMTag::CO, SAMTagValue::String(comment.replace('\t', " ")))?;
        Ok(())
    };

    /// Parse the tab-separated text tags from left to right. Earlier tag
    /// assignments remain visible if a later field fails to decode.
    pub const QUALITY_HEADER_PARSE_SAM_TAGS: Customize = |fastq, sam| {
        let text = fastq.getBaseQualityHeader().ok_or_else(|| Error::NullPointer(
            "Cannot invoke \"String.split(String)\" because the return value of \"htsjdk.samtools.fastq.FastqRecord.getBaseQualityHeader()\" is null".to_owned(),
        ))?;
        // java.lang.String.split with limit zero drops trailing empty fields.
        let fields = text.trim_end_matches('\t');
        if !fields.is_empty() {
            let codec = TextTagCodec::new();
            for token in fields.split('\t') {
                let tag = codec.decode(token).map_err(|err| {
                    Error::Format(err.getMessage().unwrap_or_default().to_owned())
                })?;
                let (key, attr) = tag.intoParts();
                // Upstream passes the unsigned wrapper to the regular attribute
                // setter. That path rejects it instead of coercing the payload.
                if attr.isUnsignedArray {
                    return Err(Error::IllegalArgument(format!(
                        "Attribute type class htsjdk.samtools.TagValueAndUnsignedArrayFlag not supported. Tag: {key}"
                    )));
                }
                sam.setAttribute(key.as_str(), attr.value)?;
            }
        }
        Ok(())
    };
}

impl fmt::Display for FastqRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}{}\n{}\n{}{}\n{}",
            FastqConstants::SEQUENCE_HEADER,
            self.getReadName().unwrap_or_default(),
            self.getReadString().unwrap_or_default(),
            FastqConstants::QUALITY_HEADER,
            self.getBaseQualityHeader().unwrap_or_default(),
            self.getBaseQualityString().unwrap_or_default(),
        )
    }
}
