/*
 * Copyright (c) 2019, The Broad Institute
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
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */

//! Decode a SAM-style header followed by five-column interval records.
//! The codec owns a supplied dictionary or observes the dictionary read from
//! the most recent header. A zero-length interval has start equal to end + 1.
#![allow(non_snake_case)]

use crate::htsjdk::{
    samtools::{
        util::{FileExtensions, FormatUtil, Interval, LineReader},
        SAMFileHeader, SAMSequenceDictionary, SAMTextHeaderCodec, SequenceView,
    },
    tribble::{
        annotation::Strand,
        readers::{AsciiLineReaderIterator, LineIterator, LineIteratorImpl, SynchronousLineReader},
        AsciiFeatureCodec, FeatureCodec, TribbleException,
    },
};
use std::{
    io::{self, Read},
    sync::Arc,
};
#[derive(Clone, Debug)]
enum References {
    Owned(SAMSequenceDictionary),
    Header(SequenceView),
}
impl References {
    fn lookup(&self, name: &str) -> Option<(Arc<str>, i32)> {
        match self {
            Self::Header(view) => view.lookup(name),
            Self::Owned(dict) => {
                let record = dict.getSequence(name)?;
                let key = record
                    .sharedSequenceName()
                    .filter(|k| k.as_ref() == name)
                    .cloned()
                    .unwrap_or_else(|| Arc::from(name));
                Some((key, record.getSequenceLength()))
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct IntervalListCodec {
    dictionary: Option<References>,
}

impl IntervalListCodec {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn withDictionary(dictionary: impl Into<Option<SAMSequenceDictionary>>) -> Self {
        Self {
            dictionary: dictionary.into().map(References::Owned),
        }
    }

    /// Decode a single line. Unknown references are skipped with a warning.
    pub fn decode(&self, line: &str) -> io::Result<Option<Interval>> {
        self.decodeWithWarnings(line, |message| {
            crate::htsjdk::samtools::util::Log::getInstance("IntervalListCodec").warn([message]);
        })
    }

    /// Capture warnings independently of the application's logging backend.
    pub(crate) fn decodeWithWarnings(
        &self,
        line: &str,
        mut warn: impl FnMut(&str),
    ) -> io::Result<Option<Interval>> {
        if line.starts_with('@') || line.trim_matches(|c| c <= ' ').is_empty() {
            return Ok(None);
        }
        let dict = self.dictionary.as_ref().ok_or_else(|| {
            io::Error::other(TribbleException::new(
                "IntervalList dictionary cannot be null when decoding a record",
            ))
        })?;
        let invalid = |message: String| io::Error::new(io::ErrorKind::InvalidInput, message);
        // Java split discards trailing empty fields. An absent interval name
        // therefore fails the same field-count check as a truncated record.
        let record = line.trim_end_matches('\t');
        let mut fields = record.split('\t');
        let [Some(sequence), Some(start), Some(end), Some(strand), Some(name), None] =
            std::array::from_fn(|_| fields.next())
        else {
            return Err(io::Error::other(TribbleException::new(format!(
                "Invalid interval record contains {} fields: {line}",
                record.split('\t').count()
            ))));
        };
        let format = FormatUtil::new();
        let start = format.parseInt(start).map_err(invalid)?;
        let end = format.parseInt(end).map_err(invalid)?;
        if start < 1 {
            return Err(invalid(format!(
                "Coordinate less than 1: start value of {start} is less than 1 and thus illegal"
            )));
        }
        if start > end.wrapping_add(1) {
            return Err(invalid(format!("Start value of {start} is greater than end + 1 for end of value: {end}. I'm afraid I cannot let you do that.")));
        }
        let direction = Strand::decode(strand);
        if direction == Strand::NONE {
            return Err(invalid(format!("Invalid strand field: {strand}")));
        }
        let negative = direction == Strand::NEGATIVE;
        let Some((reference, length)) = dict.lookup(sequence) else {
            let interval = Interval::withStrandAndName(sequence, start, end, negative, Some(name));
            warn(&format!(
                "Ignoring interval for unknown reference: {interval}"
            ));
            return Ok(None);
        };
        if length > 0 && length < end {
            return Err(invalid(format!(
                "interval with end: {end} extends beyond end of sequence with length: {length}"
            )));
        }
        Ok(Some(Interval::from_shared_contig(
            Some(reference),
            start,
            end,
            negative,
            Some(name),
        )))
    }
}

impl FeatureCodec for IntervalListCodec {
    type Record = Interval;
    type Header = SAMFileHeader;
    type Source<R: Read> = LineIteratorImpl<SynchronousLineReader<R>>;
    type IndexableSource<R: Read> = AsciiLineReaderIterator<R>;

    fn getFeatureType(&self) -> &'static str {
        "htsjdk.samtools.util.Interval"
    }
    fn canDecode(&self, path: &str) -> bool {
        path.ends_with(FileExtensions::INTERVAL_LIST)
            || path.ends_with(FileExtensions::COMPRESSED_INTERVAL_LIST)
    }
}

impl AsciiFeatureCodec for IntervalListCodec {
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<Interval>> {
        IntervalListCodec::decode(self, line)
    }
    fn readActualHeader(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<Option<SAMFileHeader>> {
        let mut input = HeaderLines { source, number: 0 };
        let mut header = SAMTextHeaderCodec::new()
            .decode(&mut input, Some("IntervalListCodec"))
            .map_err(io::Error::other)?;
        self.dictionary = Some(References::Header(
            header.getSequenceDictionaryMut().interval_view(),
        ));
        Ok(Some(header))
    }
}

/// The header decoder peeks at the first UTF-16 code unit without
/// consuming the first interval or advancing the SAM header line number.
struct HeaderLines<'a> {
    source: &'a mut dyn LineIterator,
    number: i32,
}
impl LineReader for HeaderLines<'_> {
    fn readLine(&mut self) -> io::Result<Option<String>> {
        self.number = self.number.wrapping_add(1);
        self.source.nextLine().map(Some)
    }
    fn getLineNumber(&self) -> i32 {
        self.number
    }
    fn peek(&mut self) -> io::Result<i32> {
        if !self.source.hasNext()? {
            return Ok(Self::EOF_VALUE);
        }
        self.source
            .peek()?
            .and_then(|line| line.encode_utf16().next())
            .map(i32::from)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Index 0 out of bounds for length 0",
                )
            })
    }
    fn close(&mut self) {}
}
