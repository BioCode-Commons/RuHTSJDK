/*
 * The MIT License
 *
 * Copyright (c) 2019 Nils Homer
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

//! Little-endian spill records for interval sorting. Clones share the
//! dictionary and start without streams, filenames or cursor state.
#![allow(non_snake_case)]

use super::{super::SAMSequenceDictionary, BinaryCodec, Interval, SortingCollectionCodec};
use std::io::{self, Read, Write};

pub struct IntervalCodec<'a> {
    dictionary: &'a SAMSequenceDictionary,
    binary: BinaryCodec<'a>,
}
impl Clone for IntervalCodec<'_> {
    fn clone(&self) -> Self {
        Self::new(self.dictionary)
    }
}

impl<'a> IntervalCodec<'a> {
    pub fn new(dictionary: &'a SAMSequenceDictionary) -> Self {
        Self {
            dictionary,
            binary: BinaryCodec::new(),
        }
    }
    pub fn setOutputStream(&mut self, output: impl Write + 'a) {
        self.binary.setOutputStream(output);
    }
    pub fn setOutputStreamWithFilename(&mut self, output: impl Write + 'a, filename: Option<&str>) {
        self.setOutputStream(output);
        self.binary.setOutputFileName(filename);
    }
    pub fn setInputStream(&mut self, input: impl Read + 'a) {
        self.binary.setInputStream(input);
    }
    pub fn setInputStreamWithFilename(&mut self, input: impl Read + 'a, filename: Option<&str>) {
        self.setInputStream(input);
        self.binary.setInputFileName(filename);
    }
    pub fn encode(&mut self, interval: &Interval) -> io::Result<()> {
        encode(self.dictionary, &mut self.binary, interval)
    }
    pub fn decode(&mut self) -> io::Result<Option<Interval>> {
        decode(self.dictionary, &mut self.binary)
    }
}

/// SortingCollection lends a different stream for each run.
impl SortingCollectionCodec<Interval> for IntervalCodec<'_> {
    fn encode(&mut self, value: &Interval, stream: &mut dyn Write) -> io::Result<()> {
        encode(
            self.dictionary,
            &mut BinaryCodec::fromOutputStream(stream),
            value,
        )
    }
    fn decode(&mut self, stream: &mut dyn Read) -> io::Result<Option<Interval>> {
        decode(self.dictionary, &mut BinaryCodec::fromInputStream(stream))
    }
}

fn encode(
    dict: &SAMSequenceDictionary,
    binary: &mut BinaryCodec<'_>,
    value: &Interval,
) -> io::Result<()> {
    binary.writeInt(dict.getSequenceIndex(value.getContig()))?;
    binary.writeInt(value.getStart())?;
    binary.writeInt(value.getEnd())?;
    binary.writeBoolean(value.isNegativeStrand())?;
    binary.writeBoolean(value.getName().is_some())?;
    if let Some(name) = value.getName() {
        binary.writeString(name, false, true)?;
    }
    Ok(())
}

fn decode(
    dict: &SAMSequenceDictionary,
    binary: &mut BinaryCodec<'_>,
) -> io::Result<Option<Interval>> {
    // RuntimeEOFException is caught only for the initial sequence index,
    // including a partial index. The rest of a record is mandatory.
    let index = match binary.readInt() {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    };
    let record = dict.getSequenceByIndex(index).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData,
        "Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceName()\" because the return value of \"htsjdk.samtools.SAMSequenceDictionary.getSequence(int)\" is null"))?;
    let start = binary.readInt()?;
    let end = binary.readInt()?;
    let negative = binary.readBoolean()?;
    let name = binary
        .readBoolean()?
        .then(|| binary.readNullTerminatedString())
        .transpose()?;
    Ok(Some(Interval::from_reference(
        record,
        record.getSequenceName(),
        start,
        end,
        negative,
        name.as_deref(),
    )))
}
