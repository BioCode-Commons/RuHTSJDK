/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! VCF and BCF file access over Tribble's sequential and indexed readers.
//! Unlike VCFIteratorBuilder, the file reader chooses its codec by suffix.
#![allow(non_snake_case)]
use super::{
    vcf_codec::VCFStreamCodec, VCFCodec, VCFCodecError, VCFConstants, VCFHeader, VCFReader,
    VCFStreamRecord,
};
use crate::htsjdk::{
    samtools::{
        util::{file_uri, FileExtensions, Interval, IntervalList, RuntimeIOException},
        SAMSequenceDictionary,
    },
    tribble::{AbstractFeatureReader, CloseableTribbleIterator, FeatureReader, TribbleException},
    variant::{
        bcf2::{BCF2Codec, BCF2Error},
        variantcontext::VariantContext,
    },
};
use std::{io, path::Path, sync::Arc};

type Cursor<'a> = Box<dyn CloseableTribbleIterator<VariantContext> + 'a>;

pub struct VCFFileReader {
    reader: Box<dyn FeatureReader<Record = VariantContext, Header = Arc<VCFHeader>>>,
}

/// Sequential or indexed read of records whose original encoded blocks
/// are sufficient for the consumer, e.g. for location-only traversal.
/// The ordinary VCFReader API always returns complete variant contexts.
pub struct VCFStreamReader(StreamSource);
enum StreamSource {
    Text(Box<dyn FeatureReader<Record = VCFStreamRecord, Header = Arc<VCFHeader>>>),
    Binary(VCFFileReader),
}

pub enum VCFStreamCursor<'a> {
    Text(Box<dyn CloseableTribbleIterator<VCFStreamRecord> + 'a>),
    Binary(Cursor<'a>),
}
impl Iterator for VCFStreamCursor<'_> {
    type Item = io::Result<VCFStreamRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Text(cursor) => cursor.next(),
            Self::Binary(cursor) => cursor
                .next()
                .map(|v| v.map(|vc| VCFStreamRecord::Parsed(Box::new(vc)))),
        }
    }
}
impl VCFStreamCursor<'_> {
    pub fn close(&mut self) {
        match self {
            Self::Text(cursor) => cursor.close(),
            Self::Binary(cursor) => cursor.close(),
        }
    }
}
impl VCFStreamReader {
    pub fn open(path: &Path, index: Option<&Path>) -> io::Result<Self> {
        Self::openWithRequirement(path, index, true)
    }
    pub fn openWithRequirement(
        path: &Path,
        index: Option<&Path>,
        required: bool,
    ) -> io::Result<Self> {
        if VCFFileReader::isBCF(path) {
            return VCFFileReader::open(path, index, required)
                .map(|reader| Self(StreamSource::Binary(reader)));
        }
        Self::openText(path, index, required)
    }
    /// Request the text codec explicitly, without inferring BCF from the suffix.
    pub fn openText(path: &Path, index: Option<&Path>, required: bool) -> io::Result<Self> {
        Self::openStream(path, index, required, VCFStreamCodec::default())
    }
    /// Retain END and requested INFO keys, unphased alleles, and selected
    /// extended FORMAT fields in decoded text VCF calls. Primary FORMAT
    /// fields are parsed and checked before being discarded.
    /// The raw lazy text and BCF decoder both retain all fields. Consumers
    /// must force decoding before accessing the projected genotypes.
    pub fn openProjectedVCF(
        path: &Path,
        index: Option<&Path>,
        required: bool,
        keep_info: fn(&str) -> bool,
        keys: &'static [&'static str],
    ) -> io::Result<Self> {
        if VCFFileReader::isBCF(path) {
            return Self::openWithRequirement(path, index, required);
        }
        Self::openStream(path, index, required, VCFStreamCodec::projected(keep_info, keys))
    }
    fn openStream(
        path: &Path,
        index: Option<&Path>,
        required: bool,
        codec: VCFStreamCodec,
    ) -> io::Result<Self> {
        let uri = file_uri(path)?;
        let index_uri = index.map(file_uri).transpose()?;
        let reader = AbstractFeatureReader::getFeatureReaderWithOptions(
            &uri,
            index_uri.as_deref(),
            codec,
            required,
        )?;
        if reader.getHeader().is_none() {
            return Err(io::Error::other(TribbleException::invalidHeader(
                "No VCF header found",
            )));
        }
        Ok(Self(StreamSource::Text(reader)))
    }
    pub fn getHeader(&self) -> &Arc<VCFHeader> {
        match &self.0 {
            StreamSource::Text(reader) => reader.getHeader().expect("header checked on open"),
            StreamSource::Binary(reader) => {
                reader.reader.getHeader().expect("header checked on open")
            }
        }
    }
    pub fn iterator(&mut self) -> io::Result<VCFStreamCursor<'_>> {
        match &mut self.0 {
            StreamSource::Text(reader) => reader
                .iterator()
                .map(VCFStreamCursor::Text)
                .map_err(iterator_failure),
            StreamSource::Binary(reader) => reader.iterator().map(VCFStreamCursor::Binary),
        }
    }
    pub fn query(&mut self, chrom: &str, start: i32, end: i32) -> io::Result<VCFStreamCursor<'_>> {
        match &mut self.0 {
            StreamSource::Text(reader) => reader
                .query(chrom, start, end)
                .map(VCFStreamCursor::Text)
                .map_err(iterator_failure),
            StreamSource::Binary(reader) => {
                reader.query(chrom, start, end).map(VCFStreamCursor::Binary)
            }
        }
    }
    pub fn close(&mut self) -> io::Result<()> {
        match &mut self.0 {
            StreamSource::Text(reader) => reader.close().map_err(|error| {
                translate(error, "Could not close a variant context feature reader.")
            }),
            StreamSource::Binary(reader) => reader.close(),
        }
    }
}

fn translate(error: io::Error, context: &str) -> io::Error {
    // VCFFileReader catches IOException only. Preserve runtime codec and
    // Tribble diagnostics already attached by the underlying reader.
    if error.get_ref().is_some_and(|cause| {
        cause.is::<RuntimeIOException>()
            || cause.is::<TribbleException>()
            || cause.is::<VCFCodecError>()
            || cause.is::<BCF2Error>()
    }) {
        error
    } else {
        io::Error::other(TribbleException::new(context).withCause(error))
    }
}
fn iterator_failure(error: io::Error) -> io::Error {
    translate(error, "Could not create an iterator from a feature reader.")
}

impl VCFFileReader {
    pub fn isBCF(path: impl AsRef<Path>) -> bool {
        path.as_ref()
            .to_string_lossy()
            .ends_with(FileExtensions::BCF)
    }
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::withRequirement(path, true)
    }
    pub fn withRequirement(path: impl AsRef<Path>, requireIndex: bool) -> io::Result<Self> {
        Self::open(path.as_ref(), None, requireIndex)
    }
    pub fn withIndex(path: impl AsRef<Path>, indexPath: impl AsRef<Path>) -> io::Result<Self> {
        Self::withIndexAndRequirement(path, indexPath, true)
    }
    pub fn withIndexAndRequirement(
        path: impl AsRef<Path>,
        indexPath: impl AsRef<Path>,
        requireIndex: bool,
    ) -> io::Result<Self> {
        Self::open(path.as_ref(), Some(indexPath.as_ref()), requireIndex)
    }
    fn open(path: &Path, index: Option<&Path>, required: bool) -> io::Result<Self> {
        let uri = file_uri(path)?;
        let index_uri = index.map(file_uri).transpose()?;
        let reader: Box<dyn FeatureReader<Record = VariantContext, Header = Arc<VCFHeader>>> =
            if Self::isBCF(path) {
                Box::new(AbstractFeatureReader::getBinaryFeatureReader(
                    &uri,
                    index_uri.as_deref(),
                    BCF2Codec::new(),
                    required,
                )?)
            } else {
                AbstractFeatureReader::getFeatureReaderWithOptions(
                    &uri,
                    index_uri.as_deref(),
                    VCFCodec::new(),
                    required,
                )?
            };
        if reader.getHeader().is_none() {
            return Err(io::Error::other(TribbleException::invalidHeader(
                "No VCF header found",
            )));
        }
        Ok(Self { reader })
    }
    pub fn getSequenceDictionary(
        path: impl AsRef<Path>,
    ) -> io::Result<Option<SAMSequenceDictionary>> {
        let mut reader = Self::withRequirement(path, false)?;
        let dictionary = reader
            .getHeader()
            .getSequenceDictionary()
            .map_err(io::Error::other);
        let closed = reader.close();
        let result = dictionary?;
        closed?;
        Ok(result)
    }
    pub fn getFileHeader(&self) -> &VCFHeader {
        self.getHeader()
    }
    pub fn toIntervalListFromPath(
        path: impl AsRef<Path>,
        includeFiltered: bool,
    ) -> io::Result<IntervalList> {
        let mut reader = Self::withRequirement(path, false)?;
        let intervals = reader.toIntervalList(includeFiltered);
        let closed = reader.close();
        let result = intervals?;
        closed?;
        Ok(result)
    }
    #[deprecated(note = "Use toIntervalListFromPath")]
    pub fn fromVcf(path: impl AsRef<Path>, includeFiltered: bool) -> io::Result<IntervalList> {
        Self::toIntervalListFromPath(path, includeFiltered)
    }
    pub fn toIntervalList(&mut self, includeFiltered: bool) -> io::Result<IntervalList> {
        let dictionary = self
            .getFileHeader()
            .getSequenceDictionary()
            .map_err(io::Error::other)?
            .unwrap_or_default();
        let mut result = IntervalList::withDictionary(dictionary);
        for interval in self.toIntervals(includeFiltered)? {
            result.add(interval?).map_err(|message| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    VCFCodecError::new("java.lang.IllegalArgumentException", message),
                )
            })?;
        }
        Ok(result)
    }
    pub fn toIntervals(
        &mut self,
        includeFiltered: bool,
    ) -> io::Result<impl Iterator<Item = io::Result<Interval>> + '_> {
        let mut interval_count = 0_i32;
        Ok(self.iterator()?.filter_map(move |value| {
            let vc = match value {
                Ok(vc) if !includeFiltered && vc.isFiltered() => return None,
                Ok(vc) => vc,
                Err(error) => return Some(Err(error)),
            };
            let end = match vc.getAttributeAsInt(VCFConstants::END_KEY, vc.getEnd()) {
                Ok(end) => end,
                Err(error) => return Some(Err(io::Error::other(error))),
            };
            let generated;
            let name = if vc.getID() == VCFConstants::EMPTY_ID_FIELD {
                interval_count = interval_count.wrapping_add(1);
                generated = format!("interval-{interval_count}");
                &generated
            } else {
                vc.getID()
            };
            Some(Ok(Interval::withStrandAndName(
                vc.getContig(),
                vc.getStart(),
                end,
                false,
                Some(name),
            )))
        }))
    }
}

impl VCFReader for VCFFileReader {
    fn getHeader(&self) -> &VCFHeader {
        self.reader.getHeader().expect("header checked on open")
    }
    fn iterator(&mut self) -> io::Result<Cursor<'_>> {
        self.reader.iterator().map_err(iterator_failure)
    }
    fn query(&mut self, chrom: &str, start: i32, end: i32) -> io::Result<Cursor<'_>> {
        self.reader
            .query(chrom, start, end)
            .map_err(iterator_failure)
    }
    fn close(&mut self) -> io::Result<()> {
        self.reader
            .close()
            .map_err(|error| translate(error, "Could not close a variant context feature reader."))
    }
    fn isQueryable(&mut self) -> io::Result<bool> {
        self.reader.isQueryable()
    }
}
