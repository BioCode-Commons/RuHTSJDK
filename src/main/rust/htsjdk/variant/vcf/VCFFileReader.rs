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
    /// Open an indexed stream for queries on one chromosome. For a Tabix
    /// source all index fields are checked, but only this sequence's tables
    /// are kept. BCF and non-Tabix readers use their ordinary index.
    pub fn openForChromosome(path: &Path, index: Option<&Path>, chrom: &str) -> io::Result<Self> {
        if VCFFileReader::isBCF(path) {
            return Self::open(path, index);
        }
        Self::openStream(path, index, true, VCFStreamCodec::default(), Some(chrom))
    }

    /// Request the text codec explicitly, without inferring BCF from the suffix.
    pub fn openText(path: &Path, index: Option<&Path>, required: bool) -> io::Result<Self> {
        Self::openStream(path, index, required, VCFStreamCodec::default(), None)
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
        Self::openStream(
            path,
            index,
            required,
            VCFStreamCodec::projected(keep_info, keys),
            None,
        )
    }
    fn openStream(
        path: &Path,
        index: Option<&Path>,
        required: bool,
        codec: VCFStreamCodec,
        target: Option<&str>,
    ) -> io::Result<Self> {
        let uri = file_uri(path)?;
        let index_uri = index.map(file_uri).transpose()?;
        let reader = AbstractFeatureReader::openWithTarget(
            &uri,
            index_uri.as_deref(),
            codec,
            required,
            None,
            None,
            target,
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
    /// Use the same underlying reader as query, including lazy Tribble
    /// index discovery and any errors loading that index.
    pub fn isQueryable(&mut self) -> io::Result<bool> {
        match &mut self.0 {
            StreamSource::Text(reader) => reader.isQueryable(),
            StreamSource::Binary(reader) => reader.isQueryable(),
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

/// Text reader for callers prepared to handle validated GT-only blocks.
/// Preserve the ordinary reader's error wrappers and look-ahead behavior.
pub struct VCFCallsReader {
    reader: Box<dyn FeatureReader<Record = super::VCFCallRecord, Header = Arc<VCFHeader>>>,
}
impl VCFCallsReader {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::with_codec(path, super::vcf_codec::VCFCallsCodec::default())
    }

    /// Attempt a caller-validated FORMAT projection on simple text records.
    /// The callback gets the immutable source header and original FORMAT tail.
    /// Return None for any unsupported representation. The original codec
    /// then handles the record, including malformed genotype diagnostics.
    /// A successful result supplies normalized FORMAT text, the site filter
    /// and whether at least one called genotype has a non-reference allele.
    #[doc(hidden)]
    pub fn openWithCheckedCalls(
        path: &Path,
        project: impl FnMut(&VCFHeader, &str) -> Option<(String, &'static str, bool)> + 'static,
    ) -> io::Result<Self> {
        Self::with_codec(
            path,
            super::vcf_codec::VCFCallsCodec::with_projection(Box::new(project)),
        )
    }

    fn with_codec(path: &Path, codec: super::vcf_codec::VCFCallsCodec) -> io::Result<Self> {
        let reader = AbstractFeatureReader::getFeatureReaderWithOptions(
            &file_uri(path)?,
            None,
            codec,
            false,
        )?;
        if reader.getHeader().is_none() {
            return Err(io::Error::other(TribbleException::invalidHeader(
                "No VCF header found",
            )));
        }
        Ok(Self { reader })
    }
    pub fn getFileHeader(&self) -> &VCFHeader {
        self.reader.getHeader().expect("header checked on open")
    }
    pub fn iterator(
        &mut self,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<super::VCFCallRecord> + '_>> {
        self.reader.iterator().map_err(iterator_failure)
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.reader
            .close()
            .map_err(|error| translate(error, "Could not close a variant context feature reader."))
    }
}

pub struct VCFSiteReader {
    reader: Box<dyn FeatureReader<Record = super::VCFSiteRecord, Header = Arc<VCFHeader>>>,
}

impl VCFSiteReader {
    pub fn getHeader(&self) -> Option<&Arc<VCFHeader>> {
        self.reader.getHeader()
    }

    pub fn iterator(
        &mut self,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<super::VCFSiteRecord> + '_>> {
        self.reader.iterator().map_err(iterator_failure)
    }

    pub fn close(&mut self) -> io::Result<()> {
        self.reader
            .close()
            .map_err(|error| translate(error, "Could not close a variant context feature reader."))
    }
}

impl VCFFileReader {
    /// Open a text VCF with an optional compact representation for sites
    /// requiring no genotype, annotation or allele conversion.
    pub fn openSites(path: &Path) -> io::Result<VCFSiteReader> {
        Self::openSitesWithRequirement(path, false)
    }

    /// Open a text-only compact reader with the same index requirement
    /// as the ordinary VCFFileReader constructor.
    #[doc(hidden)]
    pub fn openSitesWithRequirement(path: &Path, require_index: bool) -> io::Result<VCFSiteReader> {
        Self::open_site_reader::<false, false>(path, require_index)
    }

    /// Open a VCF or BCF for copying calls unchanged. Canonical annotated
    /// records with lazy, sorted calls can retain their original text.
    #[doc(hidden)]
    pub fn openCopySitesWithRequirement(
        path: &Path,
        require_index: bool,
    ) -> io::Result<VCFSiteReader> {
        if Self::isBCF(path) {
            return Self::binary_sites(path, require_index, transfer::sites::BCF2Codec::default());
        }
        Self::open_site_reader::<true, false>(path, require_index)
    }

    /// Materialize unselected records with the original live BCF decoder.
    /// The predicate only sees fully validated, canonical text candidates.
    #[doc(hidden)]
    pub fn openSelectedBinarySites(
        path: &Path,
        require_index: bool,
        accept: fn(&VCFHeader, &str) -> bool,
    ) -> io::Result<VCFSiteReader> {
        Self::binary_sites(
            path,
            require_index,
            transfer::sites::BCF2Codec::selected(accept),
        )
    }

    fn binary_sites(
        path: &Path,
        require_index: bool,
        codec: transfer::sites::BCF2Codec,
    ) -> io::Result<VCFSiteReader> {
        let reader = AbstractFeatureReader::getBinaryFeatureReader(
            &file_uri(path)?,
            None,
            codec,
            require_index,
        )?;
        if reader.getHeader().is_none() {
            return Err(io::Error::other(TribbleException::invalidHeader(
                "No VCF header found",
            )));
        }
        Ok(VCFSiteReader {
            reader: Box::new(reader),
        })
    }

    /// Read sites from text only. Calls may be omitted from compact records.
    /// Sorted samples permit deferring genotype validation until use.
    #[doc(hidden)]
    pub fn openProjectedSites(path: &Path, require_index: bool) -> io::Result<VCFSiteReader> {
        Self::open_site_reader::<false, true>(path, require_index)
    }

    fn open_site_reader<const COPY: bool, const PROJECT: bool>(
        path: &Path,
        require_index: bool,
    ) -> io::Result<VCFSiteReader> {
        Self::site_reader_with_codec(
            path,
            require_index,
            super::vcf_codec::VCFSiteCodec::<COPY, PROJECT>::default(),
        )
    }

    /// Copy-only opt-in for Picard tools that keep the original sample columns.
    #[doc(hidden)]
    pub fn openPicardCopySitesWithRequirement(
        path: &Path,
        require_index: bool,
    ) -> io::Result<VCFSiteReader> {
        if Self::isBCF(path) {
            return Self::openCopySitesWithRequirement(path, require_index);
        }
        Self::site_reader_with_codec(
            path,
            require_index,
            super::vcf_codec::VCFSiteCodec::for_picard_copy(),
        )
    }

    fn site_reader_with_codec<const COPY: bool, const PROJECT: bool>(
        path: &Path,
        require_index: bool,
        codec: super::vcf_codec::VCFSiteCodec<COPY, PROJECT>,
    ) -> io::Result<VCFSiteReader> {
        let reader = AbstractFeatureReader::getFeatureReaderWithOptions(
            &file_uri(path)?,
            None,
            codec,
            require_index,
        )?;
        if reader.getHeader().is_none() {
            return Err(io::Error::other(TribbleException::invalidHeader(
                "No VCF header found",
            )));
        }
        Ok(VCFSiteReader { reader })
    }

    pub fn isBCF(path: impl AsRef<Path>) -> bool {
        // Path.toUri() adds a slash for an existing directory, including
        // a symlink to a directory. Missing files still use the suffix.
        let path = path.as_ref();
        path.to_string_lossy().ends_with(FileExtensions::BCF) && !path.is_dir()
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
    /// An empty selection requests only fixed site columns. A nonempty
    /// selection retains its INFO keys and normal genotype decoding.
    #[doc(hidden)]
    pub fn withTableColumns(path: &Path, required: bool, keys: &[String]) -> io::Result<Self> {
        Self::open_inner(path, None, required, Some(VCFCodec::table_columns(keys)))
    }
    /// A table with an explicit, independent suffix can reuse rendered
    /// INFO cells. Keep any deferred calls needed after that suffix.
    #[doc(hidden)]
    pub fn withCachedTableColumns(
        path: &Path, required: bool, keys: &[String], site_only: bool,
    ) -> io::Result<Self> {
        let mut codec = VCFCodec::default_table();
        codec.retain_table_info(keys);
        if site_only { codec.retain_site_columns(); }
        Self::open_inner(path, None, required, Some(codec))
    }
    /// Fixed columns and wildcard INFO only. This request never reads the
    /// genotype cells. Reuse the default rendering cache with that constraint.
    #[doc(hidden)]
    pub fn withWildcardTable(path: &Path, required: bool) -> io::Result<Self> {
        let mut codec = VCFCodec::default_table();
        codec.retain_site_columns();
        Self::open_inner(path, None, required, Some(codec))
    }
    /// Private projection for the default table writer. After a caller
    /// supplies an INFO cell rendering, repeated records may return that
    /// text instead of the INFO map. The regular reader is unchanged.
    #[doc(hidden)]
    pub fn withDefaultTable(path: &Path, required: bool) -> io::Result<Self> {
        Self::open_inner(path, None, required, Some(VCFCodec::default_table()))
    }
    fn open(path: &Path, index: Option<&Path>, required: bool) -> io::Result<Self> {
        Self::open_inner(path, index, required, None)
    }
    fn open_inner(path: &Path, index: Option<&Path>, required: bool, table: Option<VCFCodec>) -> io::Result<Self> {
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
                    table.unwrap_or_else(VCFCodec::new),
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

use crate::htsjdk::{
    tribble::{index::tabix::TabixFormat, readers::LineIterator, AsciiFeatureCodec, FeatureCodec},
    variant::{bcf2::transfer, variantcontext::writer::VariantContextWriter},
};
use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

enum CopyMode {
    Binary(Rc<OnceCell<transfer::Plan>>),
    Text(Rc<OnceCell<TextPlan>>),
}

#[derive(Default)]
struct TextCopyCodec {
    normal: Rc<RefCell<VCFCodec>>,
    plan: Rc<OnceCell<TextPlan>>,
    encoder: BCF2Encoder,
}
impl FeatureCodec for TextCopyCodec {
    type Record = transfer::Record;
    type Header = Arc<VCFHeader>;
    type Source<R: std::io::Read> = <VCFCodec as FeatureCodec>::Source<R>;
    type IndexableSource<R: std::io::Read> = <VCFCodec as FeatureCodec>::IndexableSource<R>;
    fn getFeatureType(&self) -> &'static str {
        self.normal.borrow().getFeatureType()
    }
    fn canDecode(&self, path: &str) -> bool {
        self.normal.borrow().canDecode(path)
    }
    fn getTabixFormat(&self) -> Result<TabixFormat, TribbleException> {
        FeatureCodec::getTabixFormat(&*self.normal.borrow())
    }
}
impl AsciiFeatureCodec for TextCopyCodec {
    fn readActualHeader(
        &mut self,
        lines: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Header>> {
        AsciiFeatureCodec::readActualHeader(&mut *self.normal.borrow_mut(), lines)
    }
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<Self::Record>> {
        self.normal
            .borrow_mut()
            .decodeLine(line)
            .map(|v| v.map(|vc| transfer::Record::Parsed(Box::new(vc))))
    }
    fn decodeIterator(&mut self, lines: &mut dyn LineIterator) -> io::Result<Option<Self::Record>> {
        self.decodeLineBuffer(&mut lines.nextLine()?)
    }
    fn decodeLineBuffer(&mut self, line: &mut String) -> io::Result<Option<Self::Record>> {
        if let Some((contig, start, end, site, calls)) = self
            .plan
            .get()
            .and_then(|plan| plan.encode(line, &mut self.encoder))
        {
            // A preceding lazy genotype can still observe this record's
            // columns. Update that state before consuming the line.
            if self.normal.borrow_mut().observeEncodedBlock(line) {
                let record = transfer::Encoded::text(
                    contig,
                    start,
                    end,
                    site,
                    calls,
                    std::mem::take(line),
                    self.normal.clone(),
                );
                return Ok(Some(transfer::Record::Encoded(record)));
            }
        }
        self.decodeLine(line)
    }
}

/// One sequential conversion. Only a compatible writer can opt in.
/// The regular reader always returns complete VariantContext objects.
#[doc(hidden)]
pub struct BCFCopyReader {
    reader: Box<dyn FeatureReader<Record = transfer::Record, Header = Arc<VCFHeader>>>,
    plan: CopyMode,
}

impl BCFCopyReader {
    pub fn open(path: &Path, required: bool) -> io::Result<Self> {
        let uri = file_uri(path)?;
        let plan;
        let reader: Box<dyn FeatureReader<Record = transfer::Record, Header = Arc<VCFHeader>>> =
            if VCFFileReader::isBCF(path) {
                let codec = transfer::BCF2Codec::default();
                plan = CopyMode::Binary(codec.plan.clone());
                Box::new(AbstractFeatureReader::getBinaryFeatureReader(
                    &uri, None, codec, required,
                )?)
            } else {
                let codec = TextCopyCodec::default();
                plan = CopyMode::Text(codec.plan.clone());
                AbstractFeatureReader::getFeatureReaderWithOptions(&uri, None, codec, required)?
            };
        if reader.getHeader().is_none() {
            return Err(io::Error::other(TribbleException::invalidHeader(
                "No VCF header found",
            )));
        }
        Ok(Self { reader, plan })
    }
    pub fn getFileHeader(&self) -> &VCFHeader {
        self.reader.getHeader().expect("header checked on open")
    }
    pub(crate) fn project_to_text(&self, output: &VCFHeader) {
        if let CopyMode::Binary(slot) = &self.plan {
            if let Some(plan) = transfer::Plan::for_text(self.getFileHeader(), output) {
                let _ = slot.set(plan);
            }
        }
    }
    pub(crate) fn copy<W: VariantContextWriter + ?Sized>(
        mut self,
        writer: &mut W,
        active: Option<&VCFHeader>,
        write: impl Fn(&mut W, transfer::Encoded) -> io::Result<()>,
    ) -> io::Result<()> {
        if let Some(out) = active {
            let source = self.getFileHeader();
            match &self.plan {
                CopyMode::Binary(slot) => {
                    if let Some(p) = transfer::Plan::new(source, out) {
                        let _ = slot.set(p);
                    }
                }
                CopyMode::Text(slot) => {
                    if let Some(p) = TextPlan::new(source, out) {
                        let _ = slot.set(p);
                    }
                }
            }
        }
        {
            let mut records = self.reader.iterator().map_err(iterator_failure)?;
            for record in records.by_ref() {
                match record? {
                    transfer::Record::Encoded(raw) => write(writer, raw)?,
                    transfer::Record::Parsed(record) => writer.add(*record)?,
                }
            }
            records.close();
        }
        self.reader
            .close()
            .map_err(|e| translate(e, "Could not close a variant context feature reader."))
    }
}

use crate::htsjdk::variant::{
    bcf2::{BCF2Type as Ty, BCF2Utils},
    variantcontext::writer::BCF2Encoder,
    vcf::VCFHeaderLineType as Kind,
};
use std::collections::HashMap;
type EncodedSite = (Arc<str>, i32, i32, Vec<u8>, Vec<u8>);
struct TextPlan {
    ids: HashMap<Arc<str>, i32>,
    gt: Vec<u8>,
    count: usize,
}
impl TextPlan {
    fn new(source: &VCFHeader, out: &VCFHeader) -> Option<Self> {
        let gt = source.getFormatHeaderLine("GT")?;
        if !source.samplesWereAlreadySorted()
            || !source.hasGenotypingData()
            || source.getNGenotypeSamples() > 0x000f_ffff
            || gt.getType() != Kind::String
            || gt.getCount().ok() != Some(1)
            || source.getGenotypeSamples() != out.getGenotypeSamples()
            || source.getMetaDataInSortedOrder().ok()? != out.getMetaDataInSortedOrder().ok()?
        {
            return None;
        }
        let mut ids = HashMap::new();
        for (index, field) in out.getContigLines().into_iter().enumerate() {
            if field.getID().is_empty()
                || ids
                    .insert(Arc::<str>::from(field.getID()), i32::try_from(index).ok()?)
                    .is_some()
            {
                return None;
            }
        }
        let pos = BCF2Utils::makeDictionary(out)
            .iter()
            .position(|name| name == "GT")?;
        let mut encoder = BCF2Encoder::new();
        encoder.encodeTypedInt(pos.try_into().ok()?).ok()?;
        encoder.encodeType(2, Ty::INT8).ok()?;
        Some(Self {
            ids,
            gt: encoder.getRecordBytes(),
            count: source.getGenotypeSamples().len(),
        })
    }
    // Only ordinary biallelic records with diploid GT and no QUAL
    // or INFO. Every other case goes through the original parser.
    fn encode(&self, line: &str, out: &mut BCF2Encoder) -> Option<EncodedSite> {
        let mut parts = line.splitn(9, '\t');
        let contig = parts.next()?;
        let (name, &chromosome) = self.ids.get_key_value(contig)?;
        let position = parts.next()?;
        let pos = position.parse::<i32>().ok()?;
        let id = parts.next()?;
        let reference = parts.next()?;
        let alternate = parts.next()?;
        let missing_qual = parts.next()? == ".";
        let filter = parts.next()?;
        let missing_info = parts.next()? == ".";
        let genotypes = parts.next()?.strip_prefix("GT\t")?;
        if contig.starts_with('#')
            || !contig.bytes().all(|b| b.is_ascii_graphic())
            || !position.bytes().all(|b| b.is_ascii_digit())
            || pos < 1
            || id.is_empty()
            || id.len() > 127
            || !id.bytes().all(|b| b.is_ascii_graphic() && b != b'%')
            || reference.is_empty()
            || alternate.is_empty()
            || reference == alternate
            || reference.len() > 14
            || alternate.len() > 14
            || pos.checked_add(reference.len() as i32).is_none()
            || !reference
                .bytes()
                .chain(alternate.bytes())
                .all(|b| matches!(b, b'A' | b'C' | b'G' | b'T' | b'N'))
            || !missing_qual
            || !matches!(filter, "." | "PASS")
            || !missing_info
            || genotypes.len() + 1 != 4 * self.count
        {
            return None;
        }
        // The GT key and diploid INT8 descriptor are constant for this
        // header. Validate and emit the two alleles in a single pass.
        let mut calls = Vec::with_capacity(self.gt.len() + 2 * self.count);
        calls.extend_from_slice(&self.gt);
        let allele = |code| match code {
            b'.' => Some(0),
            b'0' => Some(2),
            b'1' => Some(4),
            _ => None,
        };
        for span in genotypes.as_bytes().chunks(4) {
            if !matches!(span, [_, b'/' | b'|', _] | [_, b'/' | b'|', _, b'\t']) {
                return None;
            }
            calls.push(allele(span[0])?);
            calls.push(allele(span[2])? | u8::from(span[1] == b'|'));
        }
        for n in [chromosome, pos - 1, reference.len() as i32] {
            out.encodeRawInt(n, Ty::INT32).ok()?;
        }
        out.encodeRawMissingValue(Ty::FLOAT).ok()?;
        out.encodeRawInt(2 << 16, Ty::INT32).ok()?;
        out.encodeRawInt((1 << 24) | self.count as i32, Ty::INT32)
            .ok()?;
        out.encodeTypedString(id).ok()?;
        out.encodeTypedString(reference).ok()?;
        out.encodeTypedString(alternate).ok()?;
        if filter == "." {
            out.encodeTypedMissing(Ty::INT8).ok()?;
        } else {
            out.encodeTypedInt(0).ok()?;
        }
        let site = out.getRecordBytes();
        Some((
            name.clone(),
            pos,
            pos + reference.len() as i32 - 1,
            site,
            calls,
        ))
    }
}

#[doc(hidden)]
pub struct VCFPositionReader {
    reader: Box<dyn FeatureReader<Record = super::vcf_codec::Position, Header = Arc<VCFHeader>>>,
}
impl VCFPositionReader {
    /// Metadata-only traversal for local text VCF. BCF uses the ordinary reader.
    pub fn open(path: &Path) -> io::Result<Self> {
        let reader = AbstractFeatureReader::getFeatureReaderWithOptions(
            &file_uri(path)?, None, super::vcf_codec::PositionCodec::new(), false,
        )?;
        if reader.getHeader().is_none() {
            return Err(io::Error::other(TribbleException::invalidHeader(
                "No VCF header found",
            )));
        }
        Ok(Self { reader })
    }
    pub fn getHeader(&self) -> &Arc<VCFHeader> {
        self.reader.getHeader().expect("header checked on open")
    }
    pub fn isQueryable(&mut self) -> io::Result<bool> { self.reader.isQueryable() }
    pub fn forEachPosition<E>(
        &mut self,
        range: Option<(&str, i32, i32)>,
        mut apply: impl FnMut(&str, i32, i32) -> Result<(), E>,
        mut map_error: impl FnMut(io::Error) -> E,
    ) -> Result<(), E> {
        use crate::htsjdk::samtools::util::Locatable;
        let cursor = match range {
            Some((contig, start, end)) => self.reader.query(contig, start, end),
            None => self.reader.iterator(),
        };
        for row in cursor.map_err(iterator_failure).map_err(&mut map_error)? {
            let row = row.map_err(&mut map_error)?;
            apply(row.getContig().unwrap_or_default(), row.getStart(), row.getEnd())?;
        }
        Ok(())
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.reader.close().map_err(|error| {
            translate(error, "Could not close a variant context feature reader.")
        })
    }
}
