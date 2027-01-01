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

//! VCF 4 reader. The default accepts VCF 4.0 through 4.3.
#![allow(non_snake_case)]
pub struct VCFCodec(super::AbstractVCFCodec);
impl VCFCodec {
    pub(super) fn site_columns() -> Self {
        let mut codec = Self::new();
        codec.0.retain_site_columns();
        codec
    }
    pub(super) fn default_table() -> Self {
        let mut codec = Self::new();
        codec.0.share_table_info();
        codec
    }
    pub(super) fn table_columns(columns: &[String]) -> Self {
        if columns.is_empty() { return Self::site_columns(); }
        let mut codec = Self::new();
        codec.0.retain_table_info(columns);
        codec
    }
    pub const VCF4_MAGIC_HEADER: &'static str = "##fileformat=VCFv4";

    /// Owned snapshot for existing Rust callers.
    pub fn parseFilters(&self, field: &str) -> Result<Option<Vec<String>>, super::VCFCodecError> {
        self.0.parseFilters(field)
    }
    /// Java-compatible list view, sharing the same cache as FILTER and FORMAT/FT.
    pub fn parseFiltersView(
        &self,
        field: &str,
    ) -> Result<Option<super::VCFFilterList>, super::VCFCodecError> {
        self.0.parseFiltersView(field)
    }

    /// Preserve all ordinary VCF checks while indexing. Canonical one-sample
    /// reference blocks need only the interval already validated by the stream codec.
    pub fn intoIndexCodec(self) -> impl crate::htsjdk::tribble::index::FactoryCodec {
        VCFStreamCodec {
            codec: self,
            ..Default::default()
        }
    }

    /// For a fixed-header reader that has checked a non-emitting reference
    /// line and has no pending genotype errors requiring its text.
    #[doc(hidden)]
    pub fn advanceValidatedReference(&mut self) {
        self.0.advanceValidatedReference();
    }
}
super::abstract_vcf_codec::codec_traits!(VCFCodec, false, VCF4_MAGIC_HEADER);

use super::{VCFHeader, VCFHeaderLineType};
use crate::htsjdk::{
    samtools::util::Locatable,
    tribble::{
        index::tabix::TabixFormat, readers::LineIterator, AsciiFeatureCodec, Feature, FeatureCodec,
        TribbleException,
    },
    variant::variantcontext::VariantContext,
};
use std::{io, sync::Arc};

/// The text variant is restricted to records for which VCFEncoder with
/// the original header would write exactly the input line, excluding EOL.
pub enum VCFStreamRecord {
    Parsed(Box<VariantContext>),
    #[non_exhaustive]
    ReferenceBlock {
        line: VCFReferenceBlock,
    },
}

/// Keep the immutable text, validated offsets and input sample together.
/// Replacing just the text would invalidate both the interval and the index.
pub struct VCFReferenceBlock {
    data: BlockStorage,
    contig_len: usize,
    start: i32,
    end: i32,
}

struct BlockLine {
    text: String,
    sample: Arc<str>,
}

enum BlockStorage {
    Owned(BlockLine),
    Indexed(Arc<BlockLine>),
}

impl BlockStorage {
    fn line(&self) -> &BlockLine {
        match self {
            Self::Owned(line) => line,
            Self::Indexed(line) => line,
        }
    }
}

// The Tribble cursor eagerly reads the next record before returning the
// current one. Rotate two small buffers. If a caller retained an earlier
// record it still has an Arc, so get_mut refuses to overwrite its contents.
#[derive(Default)]
struct IndexedLines {
    buffers: [Option<Arc<BlockLine>>; 2],
    next: usize,
}

impl IndexedLines {
    fn capture(&mut self, text: &mut String, sample: &Arc<str>) -> BlockStorage {
        if text.capacity() <= 4096 {
            let slot = self.next;
            self.next ^= 1;
            let line = self.buffers[slot].get_or_insert_with(|| Arc::new(BlockLine {
                text: String::new(),
                sample: Arc::clone(sample),
            }));
            if let Some(reusable) = Arc::get_mut(line) {
                std::mem::swap(&mut reusable.text, text);
                return BlockStorage::Indexed(Arc::clone(line));
            }
        }
        BlockStorage::Owned(BlockLine {
            text: std::mem::take(text),
            sample: Arc::clone(sample),
        })
    }
}
impl std::ops::Deref for VCFReferenceBlock {
    type Target = str;
    fn deref(&self) -> &str {
        &self.data.line().text
    }
}
impl VCFReferenceBlock {
    fn sample_name(header: &VCFHeader) -> Option<&str> {
        let [sample] = header.getGenotypeSamples() else {
            return None;
        };
        let field = header.getInfoHeaderLine("END")?;
        (header.samplesWereAlreadySorted()
            && field.getType() == VCFHeaderLineType::Integer
            && field.isFixedCount()
            && field.getCount().ok() == Some(1))
        .then_some(sample.as_str())
    }
    pub(crate) fn matches_header(&self, header: &VCFHeader) -> bool {
        Self::sample_name(header) == Some(&*self.data.line().sample)
    }
}

impl Locatable for VCFStreamRecord {
    fn getContig(&self) -> Option<&str> {
        Some(match self {
            Self::Parsed(vc) => vc.getContig(),
            Self::ReferenceBlock { line } => &line[..line.contig_len],
        })
    }
    fn getStart(&self) -> i32 {
        match self {
            Self::Parsed(vc) => vc.getStart(),
            Self::ReferenceBlock { line } => line.start,
        }
    }
    fn getEnd(&self) -> i32 {
        match self {
            Self::Parsed(vc) => vc.getEnd(),
            Self::ReferenceBlock { line } => line.end,
        }
    }
}
impl Feature for VCFStreamRecord {}

#[derive(Default)]
pub(super) struct VCFStreamCodec {
    codec: VCFCodec,
    block_sample: Option<Arc<str>>,
    indexed_lines: IndexedLines,
}

impl FeatureCodec for VCFStreamCodec {
    type Record = VCFStreamRecord;
    type Header = Arc<VCFHeader>;
    type Source<R: io::Read> = <VCFCodec as FeatureCodec>::Source<R>;
    type IndexableSource<R: io::Read> = <VCFCodec as FeatureCodec>::IndexableSource<R>;
    fn getFeatureType(&self) -> &'static str {
        self.codec.getFeatureType()
    }
    fn canDecode(&self, path: &str) -> bool {
        self.codec.canDecode(path)
    }
    fn getTabixFormat(&self) -> Result<TabixFormat, TribbleException> {
        FeatureCodec::getTabixFormat(&self.codec)
    }
}

impl VCFStreamCodec {
    pub(super) fn site_columns() -> Self {
        Self { codec: VCFCodec::site_columns(), ..Default::default() }
    }
    pub(super) fn projected(keep_info: fn(&str) -> bool, keys: &'static [&'static str]) -> Self {
        let mut stream = Self::default();
        stream.codec.0.project(keep_info, keys);
        stream
    }
    // On an indexed read Tabix has checked the ASCII prefix up to the
    // sample fields. Both record and position readers must verify the
    // single-sample header and suffix and update the same parser state.
    fn indexed_block(&mut self, line: &str, contig_len: usize, suffix: usize) -> Option<&Arc<str>> {
        let sample = self.block_sample.as_ref()?;
        if contig_len == 0 || line.starts_with('#') {
            return None;
        }
        let (fmt, value) = line.get(suffix..)?.split_once('\t')?;
        (!fmt.is_empty() && !value.is_empty() && !value.contains('\t')
            && self.codec.observeEncodedBlock(line)).then_some(sample)
    }
    fn block(&mut self, line: &str) -> Option<(usize, i32, i32, Arc<str>)> {
        fn coordinate(text: &str) -> Option<i32> {
            if !matches!(text.as_bytes().first(), Some(b'1'..=b'9')) {
                return None;
            }
            text.parse().ok()
        }
        // VCF4 retains the unparsed FORMAT and sample text in this case.
        // Only a canonical END, no ID or QUAL, and a one-base reference
        // have no formatting, trimming, ordering or MNP checks left to do.
        let source = self.block_sample.as_ref()?;
        if line.starts_with('#') || !line.is_ascii() {
            return None;
        }
        let (contig, rest) = line.split_once('\t')?;
        let (pos, rest) = rest.split_once('\t')?;
        let reference = rest.strip_prefix(".\t")?;
        if contig.is_empty()
            || !matches!(
                reference.as_bytes().first(),
                Some(b'A' | b'C' | b'G' | b'T' | b'N')
            )
        {
            return None;
        }
        let filter = reference[1..].strip_prefix("\t<NON_REF>\t.\t")?;
        let rest = filter
            .strip_prefix(".\tEND=")
            .or_else(|| filter.strip_prefix("PASS\tEND="))?;
        let (end, rest) = rest.split_once('\t')?;
        let (format, sample) = rest.split_once('\t')?;
        if format.is_empty() || sample.is_empty() || sample.contains('\t') {
            return None;
        }
        let start = coordinate(pos)?;
        let end = coordinate(end)?;
        if end < start || !self.codec.observeEncodedBlock(line) {
            return None;
        }
        Some((contig.len(), start, end, Arc::clone(source)))
    }

    fn parsed(&mut self, line: &str) -> io::Result<Option<VCFStreamRecord>> {
        self.codec
            .decodeLine(line)
            .map(|vc| vc.map(|v| VCFStreamRecord::Parsed(Box::new(v))))
    }
}

impl AsciiFeatureCodec for VCFStreamCodec {
    fn decodeIterator(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Record>> {
        self.decodeLineBuffer(&mut source.nextLine()?)
    }

    fn readActualHeader(
        &mut self,
        lines: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Header>> {
        let header = AsciiFeatureCodec::readActualHeader(&mut self.codec, lines)?;
        self.indexed_lines = IndexedLines::default();
        self.block_sample = header
            .as_deref()
            .and_then(VCFReferenceBlock::sample_name)
            .map(Arc::from);
        Ok(header)
    }
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<Self::Record>> {
        if let Some((contig_len, start, end, sample)) = self.block(line) {
            return Ok(Some(VCFStreamRecord::ReferenceBlock {
                line: VCFReferenceBlock {
                    data: BlockStorage::Owned(BlockLine { text: line.to_owned(), sample }),
                    contig_len,
                    start,
                    end,
                },
            }));
        }
        self.parsed(line)
    }
    fn decodeIndexedBlock(
        &mut self,
        line: &mut String,
        (contig_len, suffix, start, end): (usize, usize, i32, i32),
    ) -> io::Result<Option<Self::Record>> {
        if self.indexed_block(line, contig_len, suffix).is_some() {
            let sample = self.block_sample.as_ref().expect("validated single-sample header");
            return Ok(Some(VCFStreamRecord::ReferenceBlock {
                line: VCFReferenceBlock {
                    data: self.indexed_lines.capture(line, sample),
                    contig_len,
                    start,
                    end,
                },
            }));
        }
        self.decodeLineBuffer(line)
    }

    fn decodeLineBuffer(&mut self, line: &mut String) -> io::Result<Option<Self::Record>> {
        if let Some((contig_len, start, end, sample)) = self.block(line) {
            return Ok(Some(VCFStreamRecord::ReferenceBlock {
                line: VCFReferenceBlock {
                    data: BlockStorage::Owned(BlockLine { text: std::mem::take(line), sample }),
                    contig_len,
                    start,
                    end,
                },
            }));
        }
        self.parsed(line)
    }
}

// One identity for the declarations checked by a text writer. Scalar fields
// retain their original key sequence. Already ordered projections only need
// their immutable header, since no permutation has to be undone.
#[derive(Default)]
pub(crate) struct VCFSiteInfo {
    binary: Option<crate::htsjdk::variant::bcf2::transfer::SourceRow>,
    sequence: Vec<String>,
    canonical: Option<Arc<VCFHeader>>,
}
impl VCFSiteInfo {
    fn is_flag(header: &VCFHeader, key: &str) -> Option<bool> {
        let line = header.getInfoHeaderLine(key)?;
        let flag = line.getType() == VCFHeaderLineType::Flag;
        let zero = line.isFixedCount() && line.getCount().ok()? == 0;
        (flag == zero).then_some(flag)
    }
    pub(crate) fn compatible(&self, header: &VCFHeader) -> bool {
        match &self.canonical {
            Some(source) if self.binary.is_some() => {
                if crate::htsjdk::variant::bcf2::transfer::Plan::for_text(source, header).is_some()
                {
                    return true;
                }
                // FilterVcf may append site filter definitions and FORMAT/FT.
                // No projected genotype contains FT. Require every original
                // declaration to remain in input order with no replacements.
                let old = source.getMetaDataInInputOrder();
                let all = header.getMetaDataInInputOrder();
                all.starts_with(&old)
                    && source.getGenotypeSamples() == header.getGenotypeSamples()
                    && source.getVCFHeaderVersion() == header.getVCFHeaderVersion()
                    && all[old.len()..]
                        .iter()
                        .all(|line| match (line.getKey(), line.getID()) {
                            ("FILTER", Some(id)) => !source.hasFilterLine(id),
                            ("FORMAT", Some("FT")) => !source.hasFormatLine("FT"),
                            _ => false,
                        })
            }
            None => self
                .sequence
                .iter()
                .all(|key| VCFPlainSite::has_scalar_header(header, key)),
            Some(source) => {
                source
                    .getFilterLines()
                    .into_iter()
                    .all(|f| header.hasFilterLine(f.getID()))
                    && source.getInfoHeaderLines().into_iter().all(|line| {
                        let key = line.getID();
                        Self::is_flag(source, key)
                            .is_none_or(|flag| Self::is_flag(header, key) == Some(flag))
                    })
            }
        }
    }
    pub(crate) fn canonical(&self) -> bool {
        self.canonical.is_some()
    }
    pub(crate) fn same_declarations(&self, other: &Self) -> bool {
        // Text order may differ. Canonical validation depends on exactly
        // this immutable metadata, never the last record's permutation.
        self.binary.is_some() == other.binary.is_some()
            && matches!((&self.canonical, &other.canonical), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
    }
}

/// A site whose standard VCF text is unchanged by a parse/encode round trip.
/// Keep validation and interval metadata inside the same immutable value.
#[derive(Clone)]
pub struct VCFPlainSite {
    text: String,
    info_keys: Option<Arc<VCFSiteInfo>>,
    calls: Option<Arc<VCFHeader>>,
    contig_len: usize,
    start: i32,
    end: i32,
}

impl VCFPlainSite {
    pub(crate) fn binary(
        text: String,
        contig_len: usize,
        start: i32,
        end: i32,
        source: &Arc<VCFHeader>,
        row: crate::htsjdk::variant::bcf2::transfer::SourceRow,
    ) -> Self {
        Self {
            text,
            contig_len,
            start,
            end,
            info_keys: Some(Arc::new(VCFSiteInfo {
                sequence: Vec::new(),
                canonical: Some(Arc::clone(source)),
                binary: Some(row),
            })),
            calls: Some(Arc::clone(source)),
        }
    }

    // The suffix checks consume QUAL and FILTER before we split the first
    // five columns. Any extra separator is rejected by the ALT check.
    fn checked_locus(core: &str, require_alt: bool) -> Option<(usize, i32, i32)> {
        let mut fields = core.splitn(5, '\t');
        let contig = fields.next()?;
        let pos = fields.next()?;
        let id = fields.next()?;
        let reference = fields.next()?;
        let alternate = fields.next()?;
        let visible = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_graphic());
        let bases = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| matches!(b, b'A' | b'C' | b'G' | b'T' | b'N'))
        };
        if (require_alt && alternate == ".")
            || contig.starts_with('#')
            || !visible(contig)
            || !visible(id)
            || !matches!(pos.as_bytes().first(), Some(b'1'..=b'9'))
            || !bases(reference)
            || alternate == reference
            || !(alternate == "." || bases(alternate))
        {
            return None;
        }
        let start = pos.parse::<i32>().ok()?;
        let end = start.checked_add(i32::try_from(reference.len() - 1).ok()?)?;
        let contig_len = contig.len();
        Some((contig_len, start, end))
    }

    fn take(line: &mut String) -> Option<Self> {
        Self::take_prefix(line, line.len())
    }

    fn plain_locus(site: &str, require_alt: bool) -> Option<(usize, i32, i32)> {
        let core = site
            .strip_suffix("\t.\t.\t.")
            .or_else(|| site.strip_suffix("\t.\tPASS\t."))?;
        Self::checked_locus(core, require_alt)
    }

    fn take_prefix(line: &mut String, len: usize) -> Option<Self> {
        let (contig_len, start, end) = Self::plain_locus(&line[..len], false)?;
        line.truncate(len);
        Some(Self {
            text: std::mem::take(line),
            info_keys: None,
            calls: None,
            contig_len,
            start,
            end,
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// No projected INFO keys that could require a second transformation.
    #[doc(hidden)]
    pub fn has_plain_info(&self) -> bool {
        self.info_keys.is_none()
    }
    pub(crate) fn info_keys(&self) -> Option<&Arc<VCFSiteInfo>> {
        self.info_keys.as_ref()
    }

    pub(crate) fn has_scalar_header(header: &VCFHeader, key: &str) -> bool {
        header.getInfoHeaderLine(key).is_some_and(|field| {
            field.getType() != VCFHeaderLineType::Flag
                && (!field.isFixedCount() || field.getCount().is_ok_and(|n| n != 0))
        })
    }

    /// An immutable output header can reuse a successful ordered sample
    /// comparison across records from the same input. Weak handles keep an
    /// old address from being reused without retaining retired headers.
    pub(crate) fn compatible_samples(
        &self,
        header: &VCFHeader,
        checked: &mut Vec<std::sync::Weak<VCFHeader>>,
    ) -> bool {
        let Some(source) = &self.calls else {
            return !header.hasGenotypingData();
        };
        let ptr = Arc::as_ptr(source);
        if checked
            .iter()
            .any(|known| std::ptr::eq(known.as_ptr(), ptr))
        {
            return true;
        }
        if !header.hasFormatLine("GT") || header.getGenotypeSamples() != source.getGenotypeSamples()
        {
            return false;
        }
        const LIMIT: usize = 16;
        if checked.len() == LIMIT {
            checked.retain(|known| known.strong_count() > 0);
        }
        if checked.len() < LIMIT {
            checked.push(Arc::downgrade(source));
        }
        true
    }
    /// Used by binary writers and by merged headers containing samples.
    pub fn materialize(&self) -> io::Result<VariantContext> {
        // A merged header or a binary writer needs the original typed
        // attributes, including their original hash bucket order.
        if let Some(row) = self
            .info_keys
            .as_ref()
            .and_then(|keys| keys.binary.as_ref())
        {
            return row.decode(self.calls.as_ref().expect("binary source header"));
        }
        let mut codec = VCFCodec::new();
        let (prefix, calls) = if let Some(source) = &self.calls {
            codec.disableOnTheFlyModifications();
            let version = source
                .getVCFHeaderVersion()
                .unwrap_or(super::VCFHeaderVersion::VCF4_2);
            codec
                .setVCFHeader(Arc::clone(source), version)
                .map_err(io::Error::other)?;
            let n = memchr::memchr_iter(b'\t', self.text.as_bytes())
                .nth(7)
                .expect("validated sample columns");
            self.text.split_at(n)
        } else if let Some(header) = self
            .info_keys
            .as_ref()
            .and_then(|keys| keys.canonical.as_ref())
        {
            codec.disableOnTheFlyModifications();
            codec
                .setVCFHeader(Arc::clone(header), super::VCFHeaderVersion::VCF4_2)
                .map_err(io::Error::other)?;
            (self.text.as_str(), "")
        } else {
            codec
                .setVCFHeader(VCFHeader::new(), super::VCFHeaderVersion::VCF4_2)
                .map_err(io::Error::other)?;
            (self.text.as_str(), "")
        };
        // The text writer uses lexicographic INFO order. A consumer that
        // materializes a compact row (e.g. BCF) instead needs original input
        // order before Java hash-bucket iteration, including colliding keys.
        let original;
        let text = if let Some(keys) = self
            .info_keys
            .as_ref()
            .filter(|keys| !keys.sequence.is_empty())
        {
            let (site, info) = prefix.rsplit_once('\t').expect("validated INFO field");
            let raw: std::collections::HashMap<_, _> = info
                .split(';')
                .map(|entry| (entry.split_once('=').map_or(entry, |(key, _)| key), entry))
                .collect();
            let mut restored = String::with_capacity(self.text.len());
            restored.push_str(site);
            for (i, key) in keys.sequence.iter().enumerate() {
                restored.push(if i == 0 { '\t' } else { ';' });
                restored.push_str(raw[key.as_str()]);
            }
            restored.push_str(calls);
            original = restored;
            &original
        } else {
            &self.text
        };
        codec
            .decodeLine(text)?
            .ok_or_else(|| io::Error::other("Missing VCF site"))
    }
}

impl Locatable for VCFPlainSite {
    fn getContig(&self) -> Option<&str> {
        Some(&self.text[..self.contig_len])
    }
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
}
impl Feature for VCFPlainSite {}

/// Sort on the original interval without retaining an expanded record for
/// sites that can be written exactly in their original representation.
#[derive(Clone)]
pub enum VCFSiteRecord {
    Parsed(Box<VariantContext>),
    Plain(VCFPlainSite),
}
impl VCFSiteRecord {
    pub fn parsed(record: VariantContext) -> Self {
        Self::Parsed(Box::new(record))
    }
    fn location(&self) -> &dyn Locatable {
        match self {
            Self::Parsed(v) => v.as_ref(),
            Self::Plain(v) => v,
        }
    }
}
impl Locatable for VCFSiteRecord {
    fn getContig(&self) -> Option<&str> {
        self.location().getContig()
    }
    fn getStart(&self) -> i32 {
        self.location().getStart()
    }
    fn getEnd(&self) -> i32 {
        self.location().getEnd()
    }
}
impl Feature for VCFSiteRecord {}

impl VCFCodec {
    /// Only for a fixed-header reader that always discards genotypes.
    /// As in decodeLoc, require nine columns when samples are declared but
    /// do not inspect the deferred text after the eighth delimiter.
    /// Unsorted sample headers still require eager genotype validation.
    #[doc(hidden)]
    pub fn takeProjectedSite(&mut self, line: &mut String) -> Option<VCFSiteRecord> {
        let header = self.getHeader()?;
        // Materialized compact sites use the default codec name. Preserve
        // a caller-supplied source through ordinary decoding.
        if self.getName() != Some("Unknown") || !header.samplesWereAlreadySorted() {
            return None;
        }
        if !header.hasGenotypingData() {
            return self.take_plain_site(line);
        }
        let len = memchr::memchr_iter(b'\t', line.as_bytes()).nth(7)?;
        let site = VCFPlainSite::take_prefix(line, len)?;
        self.advanceValidatedReference();
        Some(VCFSiteRecord::Plain(site))
    }

    pub(super) fn take_plain_site(&mut self, line: &mut String) -> Option<VCFSiteRecord> {
        if self.getHeader()?.hasGenotypingData() {
            return None;
        }
        let site = VCFPlainSite::take(line)?;
        // The codec has a fixed sites-only header. No lazy genotype parser
        // can observe a previous row, but later failures need its line count.
        self.advanceValidatedReference();
        Some(VCFSiteRecord::Plain(site))
    }
}

#[derive(Default)]
pub(super) struct VCFSiteCodec<const COPY: bool = false, const PROJECT: bool = false>(
    VCFCodec,
    Option<VCFProjectedInfo>,
    bool,
);
impl VCFSiteCodec<true, false> {
    pub(super) fn for_picard_copy() -> Self {
        Self(VCFCodec::default(), None, true)
    }
}
impl<const COPY: bool, const PROJECT: bool> FeatureCodec for VCFSiteCodec<COPY, PROJECT> {
    type Record = VCFSiteRecord;
    type Header = Arc<VCFHeader>;
    type Source<R: io::Read> = <VCFCodec as FeatureCodec>::Source<R>;
    type IndexableSource<R: io::Read> = <VCFCodec as FeatureCodec>::IndexableSource<R>;
    fn getFeatureType(&self) -> &'static str {
        self.0.getFeatureType()
    }
    fn canDecode(&self, path: &str) -> bool {
        self.0.canDecode(path)
    }
    fn getTabixFormat(&self) -> Result<TabixFormat, TribbleException> {
        FeatureCodec::getTabixFormat(&self.0)
    }
}
impl<const COPY: bool, const PROJECT: bool> AsciiFeatureCodec for VCFSiteCodec<COPY, PROJECT> {
    fn decodeIterator(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Record>> {
        self.decodeLineBuffer(&mut source.nextLine()?)
    }

    fn readActualHeader(
        &mut self,
        lines: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Header>> {
        let header = AsciiFeatureCodec::readActualHeader(&mut self.0, lines)?;
        self.1 = header.clone().and_then(VCFProjectedInfo::new);
        if self.2 {
            if let Some(plan) = self.1.as_mut() {
                plan.enable_picard_copy();
            }
        }
        Ok(header)
    }
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<Self::Record>> {
        Ok(self.0.decodeLine(line)?.map(VCFSiteRecord::parsed))
    }
    fn decodeLineBuffer(&mut self, line: &mut String) -> io::Result<Option<Self::Record>> {
        // With an already sorted sample list, genotype decoding is lazy.
        // A consumer that discards calls can project the site immediately.
        // All other rows retain the original codec and error handling.
        if PROJECT {
            if let Some(site) = self
                .1
                .as_mut()
                .and_then(|plan| plan.takeProjectedBuffer(&mut self.0, line))
            {
                return Ok(Some(site));
            }
            return self.decodeLine(line);
        }
        if let Some(site) = self.0.take_plain_site(line) {
            return Ok(Some(site));
        }
        if let Some(site) = self
            .1
            .as_mut()
            .and_then(|plan| plan.keep_calls(&mut self.0, line))
        {
            return Ok(Some(site));
        }
        if COPY {
            if let Some(site) = self
                .1
                .as_mut()
                .and_then(|plan| plan.take_sorted_calls(&mut self.0, line))
            {
                return Ok(Some(site));
            }
        }
        self.decodeLine(line)
    }
}

/// Bounded key permutations for a fixed, sorted sample header. No values
/// or slices into an earlier input line are retained between records.
#[doc(hidden)]
pub struct VCFProjectedInfo {
    picard_copy: bool,
    // Per input header. Never cache sample values, INFO values or locations.
    checked_format: String,
    format_width: usize,
    checked_keys: Vec<(String, bool)>,
    source: Arc<VCFHeader>,
    gt_bytes: Option<usize>,
    plan: ScalarInfoPlan<false>,
    canonical: Option<Arc<VCFSiteInfo>>,
    // Bounds in the current line only. No values are retained across rows.
    fields: Vec<(usize, usize, usize)>,
    orders: Vec<(Arc<VCFSiteInfo>, Vec<usize>)>,
    declarations: std::collections::BTreeMap<String, bool>,
}

impl VCFProjectedInfo {
    pub fn new(source: Arc<VCFHeader>) -> Option<Self> {
        if !source.samplesWereAlreadySorted() {
            return None;
        }
        let gt_bytes = if source.hasGenotypingData() && source.hasFormatLine("GT") {
            source
                .getGenotypeSamples()
                .len()
                .checked_mul(4)
                .and_then(|n| n.checked_add(3))
        } else {
            None
        };
        Some(Self {
            picard_copy: false,
            checked_format: String::new(),
            format_width: 0,
            checked_keys: Vec::new(),
            gt_bytes,
            source,
            plan: ScalarInfoPlan::default(),
            declarations: std::collections::BTreeMap::new(),
            fields: Vec::new(),
            orders: Vec::new(),
            canonical: None,
        })
    }

    /// Only a text writer that does not inspect genotypes may opt in.
    /// Existing callers keep their original projected/parsed boundary.
    #[doc(hidden)]
    pub fn enable_picard_copy(&mut self) {
        self.picard_copy = true;
    }

    fn check_source(&self, codec: &VCFCodec) -> Option<()> {
        if codec.getName() != Some("Unknown")
            || !std::ptr::eq(self.source.as_ref(), codec.getHeader()?)
        {
            return None;
        }
        Some(())
    }

    fn parts<'a>(&self, codec: &VCFCodec, line: &'a str) -> Option<(&'a str, &'a str)> {
        self.check_source(codec)?;
        let len = if self.source.hasGenotypingData() {
            memchr::memchr_iter(b'\t', line.as_bytes()).nth(7)?
        } else {
            line.len()
        };
        Some(line.split_at(len))
    }

    // For sorted samples the accepted form is a GT tag followed by
    // exactly four bytes per diploid call, including each delimiter.
    // Locate that suffix from its checked width. A successful plain locus
    // check also proves that the prefix has exactly eight columns.
    pub(super) fn keep_calls(&mut self, codec: &mut VCFCodec, line: &str) -> Option<VCFSiteRecord> {
        if !self.source.hasGenotypingData() {
            return self.project(codec, line);
        }
        self.check_source(codec)?;
        let split = line.len().checked_sub(self.gt_bytes?)?;
        let (site, tail) = line.split_at_checked(split)?;
        let calls = tail.strip_prefix("\tGT")?;
        if !calls
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|v| matches!(v, [b'\t', b'0' | b'1', b'/' | b'|', b'0' | b'1']))
        {
            return None;
        }
        let mut record = if site.ends_with("\t.") {
            let (contig_len, start, end) = VCFPlainSite::plain_locus(site, true)?;
            VCFPlainSite {
                text: line.to_owned(),
                info_keys: None,
                calls: None,
                contig_len,
                start,
                end,
            }
        } else {
            // For annotated sites retain the exact original column check.
            if memchr::memchr_iter(b'\t', line.as_bytes()).nth(7)? != split
                || site.split('\t').nth(4)? == "."
            {
                return None;
            }
            let mut v = self.collect_fields(site, line.len())?;
            v.text.push_str(tail);
            v
        };
        if !codec.observeEncodedBlock(line) {
            return None;
        }
        record.calls = Some(Arc::clone(&self.source));
        Some(VCFSiteRecord::Plain(record))
    }

    // A text reader with a sorted sample header would
    // decode its ninth column lazily, then write that column unchanged.
    // Retain it only if every other field is already in final text order.
    pub(super) fn take_sorted_calls(
        &mut self,
        codec: &mut VCFCodec,
        line: &mut String,
    ) -> Option<VCFSiteRecord> {
        self.gt_bytes?;
        let (site, tail) = self.parts(codec, line)?;
        let mut columns = tail.strip_prefix('\t')?.split('\t');
        let format = columns.next()?;
        if !format.starts_with("GT:") || format.len() > 1024 {
            return None;
        }
        let fields = if self.picard_copy && format == self.checked_format {
            self.format_width
        } else {
            let mut width = 0;
            for key in format.split(':') {
                if key.is_empty() || !self.source.hasFormatLine(key) {
                    return None;
                }
                width += 1;
            }
            if self.picard_copy {
                self.checked_format.clear();
                self.checked_format.push_str(format);
                self.format_width = width;
            }
            width
        };
        for _ in self.source.getGenotypeSamples() {
            let sample = columns.next()?;
            if sample.is_empty()
                || !sample.bytes().all(|b| b.is_ascii_graphic())
                || memchr::memchr_iter(b':', sample.as_bytes()).count() + 1 != fields
            {
                return None;
            }
        }
        if columns.next().is_some() {
            return None;
        }
        let (contig_len, start, end, ordered) = if self.picard_copy {
            self.canonical_locus_at(site, true, None)?
        } else {
            self.canonical_locus(site)?
        };
        let (text, keys) = if ordered {
            if !codec.observeEncodedBlock(line) {
                return None;
            }
            (
                std::mem::take(line),
                Arc::clone(self.canonical_declarations()),
            )
        } else if self.picard_copy {
            let (mut sorted, keys) = self.reorder_info(site)?;
            if !keys.canonical() || !codec.observeEncodedBlock(line) {
                return None;
            }
            sorted.push_str(tail);
            (sorted, keys)
        } else {
            return None;
        };
        Some(VCFSiteRecord::Plain(VCFPlainSite {
            text,
            info_keys: Some(keys),
            calls: Some(Arc::clone(&self.source)),
            contig_len,
            start,
            end,
        }))
    }

    /// Project the first eight columns when genotypes will be discarded.
    /// Leave the caller's buffer intact unless projection succeeds. The
    /// sample boundary and header identity are only checked once.
    #[doc(hidden)]
    pub fn takeProjectedBuffer(
        &mut self,
        codec: &mut VCFCodec,
        line: &mut String,
    ) -> Option<VCFSiteRecord> {
        let (len, info_start) = if !self.picard_copy {
            (self.parts(codec, line)?.0.len(), None)
        } else if self.source.hasGenotypingData() {
            self.check_source(codec)?;
            let mut tabs = memchr::memchr_iter(b'\t', line.as_bytes());
            let info_start = tabs.nth(6)? + 1;
            (tabs.next()?, Some(info_start))
        } else {
            self.check_source(codec)?;
            (line.len(), None)
        };
        let record = if let Some(plain) = VCFPlainSite::take_prefix(line, len) {
            plain
        } else if let Some(sorted) = match info_start {
            Some(_) => self.collect_fields_at(&line[..len], len, info_start),
            None => self.collect_fields(&line[..len], len),
        } {
            sorted
        } else {
            let locus = if self.picard_copy {
                self.canonical_locus_at(&line[..len], true, info_start)?
            } else {
                self.canonical_locus(&line[..len])?
            };
            // Avoid keeping an entire cohort string behind a tiny site.
            let text = if !locus.3 || line.capacity() > len.saturating_mul(4) {
                std::borrow::Cow::Borrowed(&line[..len])
            } else {
                line.truncate(len);
                std::borrow::Cow::Owned(std::mem::take(line))
            };
            match text {
                std::borrow::Cow::Owned(text) => self.canonical_record(text, locus)?,
                borrowed => self.canonical_record_text(borrowed, locus)?,
            }
        };
        codec.advanceValidatedReference();
        Some(VCFSiteRecord::Plain(record))
    }

    pub fn project(&mut self, codec: &mut VCFCodec, line: &str) -> Option<VCFSiteRecord> {
        let (site, _) = self.parts(codec, line)?;
        let record = match self.collect_fields(site, site.len()) {
            Some(record) => record,
            None => {
                let locus = self.canonical_locus(site)?;
                self.canonical_record(site.to_owned(), locus)?
            }
        };
        codec.advanceValidatedReference();
        Some(VCFSiteRecord::Plain(record))
    }

    // A canonical nonnegative quality with at most eight integer digits
    // and zero or two fractional digits stays inside the same hundredth.
    // Decimal parsing and the two f64 scale operations together introduce
    // less than 1e-6 absolute error below 1e8. The nearest rounding boundary
    // is 0.005 away. VCFEncoder omits a zero fractional part.
    fn short_canonical_quality(value: &str) -> bool {
        let bytes = value.as_bytes();
        let integer = match bytes {
            [whole @ .., b'.', a @ b'0'..=b'9', b @ b'0'..=b'9'] => {
                if (*a, *b) == (b'0', b'0') {
                    return false;
                }
                whole
            }
            digits => digits,
        };
        matches!(integer.len(), 1..=8)
            && (integer.len() == 1 || integer[0] != b'0')
            && integer.iter().all(u8::is_ascii_digit)
    }
    // Callers verify identity against this plan's immutable header first.
    // Only cache declarations. Unknown fields and inconsistent
    // Number/Type combinations still take the full parser path.
    fn declared_flag(&mut self, key: &str) -> Option<bool> {
        if let Some(&flag) = self.declarations.get(key) {
            return Some(flag);
        }
        let flag = VCFSiteInfo::is_flag(&self.source, key)?;
        // Bound the cache by the same key count as a compact INFO row.
        if self.declarations.len() < 128 && key.len() <= 65536 / 128 {
            self.declarations.insert(key.to_owned(), flag);
        }
        Some(flag)
    }

    // A no-samples projection may already be exactly the text VCFEncoder
    // would emit. Require a complete fixed-field check, identical quality
    // formatting, unique ASCII keys and declared bare flags.
    // Do not consume the line on any mismatch.
    fn canonical_locus(&mut self, site: &str) -> Option<(usize, i32, i32, bool)> {
        self.canonical_locus_at(site, false, None)
    }

    fn canonical_locus_at(
        &mut self,
        site: &str,
        allow_lists: bool,
        info_start: Option<usize>,
    ) -> Option<(usize, i32, i32, bool)> {
        if !self.source.hasGenotypingData()
            || self.source.getVCFHeaderVersion().is_some_and(|v| {
                !(super::VCFHeaderVersion::VCF4_0..=super::VCFHeaderVersion::VCF4_2).contains(&v)
            })
        {
            return None;
        }
        let (prefix, info) = Self::info_parts(site, info_start)?;
        let mut parts = prefix.rsplitn(3, '\t');
        let filter = parts.next()?;
        let qual = parts.next()?;
        let core = parts.next()?;
        // A declared singleton needs no FILTER sort or separator handling.
        if !matches!(filter, "." | "PASS")
            && (filter.is_empty()
                || filter == "0"
                || !filter
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                || !self.source.hasFilterLine(filter))
        {
            return None;
        }
        if qual == "."
            || qual.is_empty()
            || qual.len() > 24
            || info == "."
            || info.is_empty()
            || info.len() > 65536
        {
            return None;
        }
        let (contig_len, start, end) = VCFPlainSite::checked_locus(core, true)?;
        if !Self::short_canonical_quality(qual) {
            if !qual.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                return None;
            }
            let error = super::AbstractVCFCodec::parseQual(qual).ok()?;
            if !error.is_finite() || error > 0.0 || error == VariantContext::NO_LOG10_PERROR {
                return None;
            }
            let encoded = VariantContext::format_decimal(error * -10.0 + 0.0, 2);
            if qual != encoded.strip_suffix(".00").unwrap_or(&encoded) {
                return None;
            }
        }
        let mut ordered = true;
        let mut last = "";
        self.fields.clear();
        let mut offset = site.len() - info.len();
        for token in info.split(';') {
            let (key, flag) = match token.split_once('=') {
                Some((key, v)) if Self::canonical_value(v, allow_lists) => (key, false),
                None => (token, true),
                _ => return None,
            };
            let i = self.fields.len();
            if i >= 128 || key.is_empty() || key == last || key == "END" {
                return None;
            }
            // A positional hit proves only the spelling and declaration.
            // The value, duplicates, bounds and order are checked on every row.
            let known = self.picard_copy
                && self
                    .checked_keys
                    .get(i)
                    .is_some_and(|(name, bare)| name.as_str() == key && *bare == flag);
            if !known {
                if !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                    || self.declared_flag(key)? != flag
                {
                    return None;
                }
                if self.picard_copy && key.len() <= 128 {
                    if i == self.checked_keys.len() {
                        self.checked_keys.push((key.to_owned(), flag));
                    } else if let Some((name, bare)) = self.checked_keys.get_mut(i) {
                        name.clear();
                        name.push_str(key);
                        *bare = flag;
                    }
                }
            }
            ordered &= last < key;
            last = key;
            self.fields
                .push((offset, offset + key.len(), offset + token.len()));
            offset += token.len() + 1;
        }
        Some((contig_len, start, end, ordered))
    }

    // VCF 4.0-4.2 splits plain text on commas and joins nonempty
    // elements verbatim. Reject escapes and irregular lists for full decoding.
    #[inline]
    fn canonical_value(value: &str, lists: bool) -> bool {
        let bytes = value.as_bytes();
        if bytes.is_empty() || bytes.first() == Some(&b',') || bytes.last() == Some(&b',') {
            return false;
        }
        let valid = |b: u8| b.is_ascii_graphic() & (b != b'%') & (b != b'=') & (b != b'\\');
        let (chunks, tail) = bytes.as_chunks::<16>();
        if !chunks
            .iter()
            .all(|chunk| chunk.iter().fold(true, |ok, &b| ok & valid(b)))
            || !tail.iter().all(|&b| valid(b))
        {
            return false;
        }
        if lists {
            !value.contains(",,")
        } else {
            !value.contains(',')
        }
    }

    fn canonical_declarations(&mut self) -> &Arc<VCFSiteInfo> {
        self.canonical.get_or_insert_with(|| {
            Arc::new(VCFSiteInfo {
                binary: None,
                sequence: Vec::new(),
                canonical: Some(Arc::new(VCFHeader::fromMetaData(
                    self.source.getMetaDataInInputOrder(),
                ))),
            })
        })
    }

    // A sorted row shares just the checked declarations. Retain the original
    // key sequence only when VCF text order differs, so later materialization
    // sees the source order even for Java hash collisions and bare flags.
    fn canonical_record(
        &mut self,
        mut text: String,
        (contig_len, start, end, ordered): (usize, i32, i32, bool),
    ) -> Option<VCFPlainSite> {
        let keys = if ordered {
            Arc::clone(self.canonical_declarations())
        } else {
            let (sorted, keys) = self.reorder_info(&text)?;
            text = sorted;
            keys
        };
        Some(VCFPlainSite {
            text,
            info_keys: Some(keys),
            calls: None,
            contig_len,
            start,
            end,
        })
    }

    fn canonical_record_text(
        &mut self,
        text: std::borrow::Cow<'_, str>,
        (contig_len, start, end, ordered): (usize, i32, i32, bool),
    ) -> Option<VCFPlainSite> {
        let (text, keys) = if ordered {
            (text.into_owned(), Arc::clone(self.canonical_declarations()))
        } else {
            self.reorder_info(&text)?
        };
        Some(VCFPlainSite {
            text,
            info_keys: Some(keys),
            calls: None,
            contig_len,
            start,
            end,
        })
    }

    fn reorder_info(&mut self, text: &str) -> Option<(String, Arc<VCFSiteInfo>)> {
        let mut selected = self.orders.iter().position(|(keys, _)| {
            keys.sequence.len() == self.fields.len()
                && keys
                    .sequence
                    .iter()
                    .zip(&self.fields)
                    .all(|(key, &(lo, hi, _))| key == &text[lo..hi])
        });
        if selected.is_none() {
            if self
                .fields
                .iter()
                .map(|&(lo, hi, _)| hi - lo)
                .sum::<usize>()
                > 8192
            {
                return None;
            }
            let sequence: Vec<_> = self
                .fields
                .iter()
                .map(|&(lo, hi, _)| text[lo..hi].to_owned())
                .collect();
            let mut order: Vec<_> = (0..sequence.len()).collect();
            order.sort_unstable_by(|&a, &b| sequence[a].cmp(&sequence[b]));
            if order.windows(2).any(|w| sequence[w[0]] == sequence[w[1]]) {
                return None;
            }
            let keys = Arc::new(VCFSiteInfo {
                binary: None,
                sequence,
                canonical: self.canonical_declarations().canonical.clone(),
            });
            if self.orders.len() == 8 {
                self.orders.pop();
            }
            selected = Some(self.orders.len());
            self.orders.push((keys, order));
        }
        // Adjacent sites often differ only in optional annotations.
        // Reuse just their checked key order, never values or field lengths.
        self.orders[..=selected?].rotate_right(1);
        let (keys, order) = &self.orders[0];
        let mut sorted = String::with_capacity(text.len());
        sorted.push_str(&text[..self.fields.first()?.0]);
        for (i, &index) in order.iter().enumerate() {
            if i != 0 {
                sorted.push(';');
            }
            let (lo, _, hi) = self.fields[index];
            sorted.push_str(&text[lo..hi]);
        }
        Some((sorted, Arc::clone(keys)))
    }

    fn info_parts(site: &str, info_start: Option<usize>) -> Option<(&str, &str)> {
        match info_start {
            Some(i) => Some((&site[..i - 1], &site[i..])),
            None => site.rsplit_once('\t'),
        }
    }

    fn collect_fields(&mut self, site: &str, capacity: usize) -> Option<VCFPlainSite> {
        self.collect_fields_at(site, capacity, None)
    }

    fn collect_fields_at(
        &mut self,
        site: &str,
        capacity: usize,
        info_start: Option<usize>,
    ) -> Option<VCFPlainSite> {
        let (prefix, info) = Self::info_parts(site, info_start)?;
        if !(prefix.ends_with("\t.\t.") || prefix.ends_with("\t.\tPASS"))
            || info.len() > 65536
            || !info.contains('=')
        {
            return None;
        }
        let mut stem = String::with_capacity(capacity);
        stem.push_str(prefix);
        stem.push_str("\t.");
        let mut record = VCFPlainSite::take(&mut stem)?;
        record.text.pop();
        record.info_keys = Some(
            self.plan
                .reorder_into(info, &self.source, &mut record.text)?,
        );
        Some(record)
    }
}

/// Column offsets for a fixed, sorted header and a requested output sample
/// order. Only blocks validated as complete, diploid GT-only records qualify.
#[doc(hidden)]
pub struct VCFSelectedSamples {
    source: Arc<VCFHeader>,
    target: Arc<VCFHeader>,
    offsets: Vec<Option<usize>>,
}
impl VCFSelectedSamples {
    pub fn new(source: Arc<VCFHeader>, samples: &[&str]) -> Option<Self> {
        if samples.is_empty()
            || !source.samplesWereAlreadySorted()
            || !source.hasGenotypingData()
            || !source.hasFormatLine("GT")
        {
            return None;
        }
        let names = source.getSampleNameToOffset()?;
        let mut offsets = Vec::with_capacity(samples.len());
        for &sample in samples {
            let offset = if let Some(&slot) = names.get(sample) {
                let slot = usize::try_from(slot).ok()?;
                if source.getGenotypeSamples().get(slot)? != sample {
                    return None;
                }
                Some(slot.checked_mul(4)?)
            } else {
                None
            };
            offsets.push(offset);
        }
        let target = Arc::new(
            VCFHeader::fromMetaDataAndSamples(
                source.getMetaDataInInputOrder(),
                samples.iter().map(|s| (*s).to_owned()).collect(),
            )
            .ok()?,
        );
        if !target.samplesWereAlreadySorted() || target.getGenotypeSamples().len() != samples.len()
        {
            return None;
        }
        Some(Self {
            source,
            target,
            offsets,
        })
    }

    pub fn retain(&self, site: &mut VCFPlainSite) -> bool {
        let Some(actual) = &site.calls else {
            return false;
        };
        // Canonical INFO with a call block is a rich text row,
        // never a sequence of four-byte diploid GT entries.
        if !Arc::ptr_eq(actual, &self.source)
            || site.info_keys().is_some_and(|keys| keys.canonical())
        {
            return false;
        }
        let start = site.text.len() - self.source.getGenotypeSamples().len() * 4;
        let calls = &site.text[start..];
        let mut selected = String::with_capacity(self.offsets.len() * 4);
        for offset in &self.offsets {
            if let Some(i) = *offset {
                selected.push_str(&calls[i..i + 4]);
            } else {
                // The normal encoder uses getMaxPloidy(2). These records
                // contain only diploid calls, including the empty subset.
                selected.push_str("\t./.");
            }
        }
        site.text.truncate(start);
        site.text.push_str(&selected);
        site.calls = Some(Arc::clone(&self.target));
        true
    }
}

/// Canonical diploid text records with scalar annotations, no QUAL and exactly two
/// literal alleles. Offsets, location, source header and text stay together.
#[derive(Clone)]
pub struct VCFCallBlock {
    line: String,
    contig_len: usize,
    start: i32,
    end: i32,
    filter_start: usize,
    calls_start: usize,
    has_alt: bool,
    data: Option<Box<CheckedCallData>>,
    source: Arc<VCFHeader>,
}

impl VCFCallBlock {
    pub fn hasAlternateCall(&self) -> bool {
        self.has_alt
    }

    pub fn materialize(&self) -> io::Result<VariantContext> {
        let mut codec = VCFCodec::new();
        codec.disableOnTheFlyModifications();
        let version = self
            .source
            .getVCFHeaderVersion()
            .unwrap_or(super::VCFHeaderVersion::VCF4_2);
        codec
            .setVCFHeader(Arc::clone(&self.source), version)
            .map_err(io::Error::other)?;
        codec
            .decodeLine(&self.line)?
            .ok_or_else(|| io::Error::other("Missing VCF calls"))
    }

    pub fn projectedSiteFilter(&self) -> Option<&'static str> {
        match self.data.as_deref() {
            Some(CheckedCallData::Format { filter, .. }) => Some(*filter),
            _ => None,
        }
    }

    pub(crate) fn matches_header(&self, header: &VCFHeader) -> bool {
        self.source.getGenotypeSamples() == header.getGenotypeSamples()
            && match self.data.as_deref() {
                None => true,
                Some(CheckedCallData::Info { keys, .. }) => keys.compatible(header),
                Some(CheckedCallData::Format { text, .. }) => {
                    text.split_once('\t').is_some_and(|(format, _)| {
                        format.split(':').all(|key| header.hasFormatLine(key))
                    })
                }
            }
    }

    pub(crate) fn append_filtered(&self, dst: &mut String, site: &str, gt: &str) {
        dst.push_str(&self.line[..self.filter_start]);
        dst.push_str(site);
        dst.push('\t');
        match self.data.as_deref() {
            None => dst.push('.'),
            Some(CheckedCallData::Info { text, .. }) => dst.push_str(text),
            Some(CheckedCallData::Format { text, .. }) => {
                dst.push_str(".\t");
                dst.push_str(text);
                return;
            }
        }
        dst.push_str("\tGT");
        let calls = &self.line[self.calls_start..];
        if gt.is_empty() {
            dst.push_str(calls);
        } else {
            dst.push_str(":FT");
            for offset in (0..calls.len()).step_by(4) {
                dst.push_str(&calls[offset..offset + 4]);
                dst.push(':');
                dst.push_str(gt);
            }
        }
    }
}

impl Locatable for VCFCallBlock {
    fn getContig(&self) -> Option<&str> {
        Some(&self.line[..self.contig_len])
    }
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
}
impl Feature for VCFCallBlock {}

#[derive(Clone)]
pub enum VCFCallRecord {
    Parsed(Box<VariantContext>),
    Calls(Box<VCFCallBlock>),
}
impl VCFCallRecord {
    fn location(&self) -> &dyn Locatable {
        match self {
            Self::Parsed(v) => v.as_ref(),
            Self::Calls(v) => v.as_ref(),
        }
    }
    pub fn materialize(self) -> io::Result<VariantContext> {
        match self {
            Self::Parsed(v) => Ok(*v),
            Self::Calls(v) => v.materialize(),
        }
    }
}
impl Locatable for VCFCallRecord {
    fn getContig(&self) -> Option<&str> {
        self.location().getContig()
    }
    fn getStart(&self) -> i32 {
        self.location().getStart()
    }
    fn getEnd(&self) -> i32 {
        self.location().getEnd()
    }
}
impl Feature for VCFCallRecord {}

type CallProjection = Box<dyn FnMut(&VCFHeader, &str) -> Option<(String, &'static str, bool)>>;

#[derive(Default)]
pub(super) struct VCFCallsCodec {
    projection: Option<CallProjection>,
    codec: VCFCodec,
    source: Option<Arc<VCFHeader>>,
    annotations: ScalarInfoPlan<true>,
}
impl VCFCallsCodec {
    pub(super) fn with_projection(project: CallProjection) -> Self {
        Self {
            projection: Some(project),
            ..Self::default()
        }
    }

    fn calls(&mut self, line: &mut String) -> Option<VCFCallBlock> {
        let source = self.source.as_ref()?;
        let width = source.getGenotypeSamples().len().checked_mul(4)?;
        // Preserve the cheap constant-width check for plain GT records.
        let plain = line
            .len()
            .checked_sub(width)
            .and_then(|i| Some((line.get(..i)?.strip_suffix("\tGT")?, i)));
        let (site, calls_start, prepared) = if let Some((site, i)) = plain {
            (site, i, false)
        } else {
            self.projection.as_ref()?;
            let end = memchr::memchr_iter(b'\t', line.as_bytes()).nth(7)?;
            if !line[end + 1..].starts_with("GT:") {
                return None;
            }
            (&line[..end], end + 1, true)
        };
        let samples = &line[calls_start..];
        let (prefix, info) = site.rsplit_once('\t')?;
        let (core, filter_start) = if let Some(core) = prefix.strip_suffix("\t.\t.") {
            (core, prefix.len() - 1)
        } else {
            (prefix.strip_suffix("\t.\tPASS")?, prefix.len() - 4)
        };
        let (contig_len, start, end) = VCFPlainSite::checked_locus(core, true)?;
        let (has_alt, data) = if prepared {
            // Keep annotated sites on the ordinary path: they may influence
            // other filters, in particular the order of validation failures.
            if info != "." {
                return None;
            }
            let (text, filter, any) = self.projection.as_mut()?(source, samples)?;
            if text.contains(['\r', '\n'])
                || memchr::memchr_iter(b'\t', text.as_bytes()).count()
                    != source.getGenotypeSamples().len()
            {
                return None;
            }
            (
                any,
                Some(Box::new(CheckedCallData::Format { text, filter })),
            )
        } else {
            let mut has_alt = false;
            for call in samples.as_bytes().as_chunks::<4>().0 {
                if !matches!(call, [b'\t', b'0' | b'1', b'/' | b'|', b'0' | b'1']) {
                    return None;
                }
                has_alt |= call[1] == b'1' || call[3] == b'1';
            }
            let annotations = if info == "." {
                None
            } else {
                if info.len() > 65536 || !info.contains('=') {
                    return None;
                }
                let mut text = String::with_capacity(info.len());
                let keys = self.annotations.reorder_into(info, source, &mut text)?;
                Some(Box::new(CheckedCallData::Info { text, keys }))
            };
            (has_alt, annotations)
        };
        // A lazy decoder retained by the previous row must observe the same
        // last line and split fields when reporting an error after read-ahead.
        if !self.codec.observeEncodedBlock(line) {
            return None;
        }
        Some(VCFCallBlock {
            line: std::mem::take(line),
            contig_len,
            start,
            end,
            filter_start,
            calls_start,
            has_alt,
            data,
            source: Arc::clone(source),
        })
    }
}
impl FeatureCodec for VCFCallsCodec {
    type Record = VCFCallRecord;
    type Header = Arc<VCFHeader>;
    type Source<R: io::Read> = <VCFCodec as FeatureCodec>::Source<R>;
    type IndexableSource<R: io::Read> = <VCFCodec as FeatureCodec>::IndexableSource<R>;
    fn getFeatureType(&self) -> &'static str {
        self.codec.getFeatureType()
    }
    fn canDecode(&self, path: &str) -> bool {
        self.codec.canDecode(path)
    }
    fn getTabixFormat(&self) -> Result<TabixFormat, TribbleException> {
        FeatureCodec::getTabixFormat(&self.codec)
    }
}
impl AsciiFeatureCodec for VCFCallsCodec {
    fn decodeIterator(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Record>> {
        self.decodeLineBuffer(&mut source.nextLine()?)
    }
    fn readActualHeader(
        &mut self,
        lines: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Header>> {
        let header = AsciiFeatureCodec::readActualHeader(&mut self.codec, lines)?;
        self.annotations = ScalarInfoPlan::default();
        self.source = header
            .as_ref()
            .filter(|h| {
                h.samplesWereAlreadySorted() && h.hasGenotypingData() && h.hasFormatLine("GT")
            })
            .cloned();
        Ok(header)
    }
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<Self::Record>> {
        Ok(self
            .codec
            .decodeLine(line)?
            .map(|v| VCFCallRecord::Parsed(Box::new(v))))
    }
    fn decodeLineBuffer(&mut self, line: &mut String) -> io::Result<Option<Self::Record>> {
        if let Some(calls) = self.calls(line) {
            return Ok(Some(VCFCallRecord::Calls(Box::new(calls))));
        }
        self.decodeLine(line)
    }
}

#[derive(Clone)]
enum CheckedCallData {
    Info {
        text: String,
        keys: Arc<VCFSiteInfo>,
    },
    Format {
        text: String,
        filter: &'static str,
    },
}
// A fixed-header cache of one validated sequence. FS and QD have to be
// evaluated by the ordinary filters. END and flag fields also need the
// complete decoder, including its exception and iteration order.
#[derive(Default)]
struct ScalarInfoPlan<const FILTER: bool> {
    keys: Arc<VCFSiteInfo>,
    order: Vec<usize>,
}
impl<const FILTER: bool> ScalarInfoPlan<FILTER> {
    // A cache hit validates the keys, separators and scalar text in one
    // traversal. Capture offsets only after checking the complete value.
    // A changed layout must leave the output untouched for the full parser.
    fn append_cached(&self, info: &str, dst: &mut String) -> Option<()> {
        if self.keys.sequence.is_empty() {
            return None;
        }
        let mut offsets = [0u32; 129];
        let mut tail = info;
        for (i, key) in self.keys.sequence.iter().enumerate() {
            let value = tail.strip_prefix(key.as_str())?.strip_prefix('=')?;
            let n = value
                .bytes()
                .take_while(|b| {
                    b.is_ascii_graphic() && !matches!(b, b',' | b'%' | b'=' | b'\\' | b';')
                })
                .count();
            if n == 0 {
                return None;
            }
            // Only ASCII bytes were consumed, so slicing cannot split UTF-8.
            tail = &value[n..];
            offsets[i + 1] = u32::try_from(info.len() - tail.len() + 1).ok()?;
            if i + 1 < self.keys.sequence.len() {
                tail = tail.strip_prefix(';')?;
            }
        }
        if !tail.is_empty() {
            return None;
        }
        for (n, &i) in self.order.iter().enumerate() {
            if n != 0 {
                dst.push(';');
            }
            dst.push_str(&info[offsets[i] as usize..offsets[i + 1] as usize - 1]);
        }
        Some(())
    }

    fn layout(&mut self, fields: &[&str], source: &VCFHeader) -> Option<()> {
        let mut keys = Vec::with_capacity(fields.len());
        let mut bytes = 0;
        for field in fields {
            let key = field.split_once('=')?.0;
            bytes += key.len();
            // END can override the interval. Flags can consume a zero or
            // suppress the equals sign. Both require the complete decoder.
            if bytes > 8192
                || key.is_empty()
                || key == "END"
                || (FILTER && matches!(key, "FS" | "QD"))
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                || !VCFPlainSite::has_scalar_header(source, key)
            {
                return None;
            }
            keys.push(key.to_owned());
        }
        // All keys are ASCII here, so byte order equals Java UTF-16 order.
        let mut order: Vec<_> = (0..keys.len()).collect();
        order.sort_unstable_by(|&a, &b| keys[a].cmp(&keys[b]));
        if order.windows(2).any(|w| keys[w[0]] == keys[w[1]]) {
            return None;
        }
        self.keys = Arc::new(VCFSiteInfo {
            binary: None,
            sequence: keys,
            canonical: None,
        });
        self.order = order;
        Some(())
    }

    fn reorder_into(
        &mut self,
        info: &str,
        source: &VCFHeader,
        text: &mut String,
    ) -> Option<Arc<VCFSiteInfo>> {
        if self.append_cached(info, text).is_some() {
            return Some(Arc::clone(&self.keys));
        }
        let mut fields = Vec::with_capacity(self.keys.sequence.len());
        for item in info.split(';') {
            let (_, value) = item.split_once('=')?;
            // These scalar strings are never decoded, escaped, or parsed as
            // numbers. In particular do not accept empty text, percent escapes,
            // commas, controls, or a flag with a literal zero.
            if fields.len() == 128
                || value.is_empty()
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !matches!(b, b',' | b'%' | b'=' | b'\\'))
            {
                return None;
            }
            fields.push(item);
        }

        self.layout(&fields, source)?;
        for (n, &i) in self.order.iter().enumerate() {
            if n != 0 {
                text.push(';');
            }
            text.push_str(fields[i]);
        }
        Some(Arc::clone(&self.keys))
    }
}

// A counting reader never exports encoded alleles, attributes or calls.
// Its private record type carries only the checked interval.
pub(super) struct Position {
    contig: Arc<str>,
    start: i32,
    end: i32,
}
impl Locatable for Position {
    fn getContig(&self) -> Option<&str> { Some(&self.contig) }
    fn getStart(&self) -> i32 { self.start }
    fn getEnd(&self) -> i32 { self.end }
}
impl Feature for Position {}
pub(super) struct PositionCodec {
    source: VCFStreamCodec,
    contig: Arc<str>,
}
impl PositionCodec {
    pub(super) fn new() -> Self {
        Self { source: VCFStreamCodec::site_columns(), contig: Arc::from("") }
    }
    fn position(&mut self, contig: &str, start: i32, end: i32) -> Position {
        if &*self.contig != contig {
            self.contig = Arc::from(contig);
        }
        Position { contig: Arc::clone(&self.contig), start, end }
    }
    fn checked(&mut self, line: &str) -> Option<Position> {
        let header = self.source.codec.getHeader()?;
        if !header.samplesWereAlreadySorted() { return None; }
        // Only sorted, fixed-header VCF readers may discard lazy calls.
        // Reject uncertain values to the ordinary decoder without advancing it.
        let mut separators = memchr::memchr_iter(b'\t', line.as_bytes());
        let a = separators.nth(4)?;
        let b = separators.next()?;
        let c = separators.next()?;
        let d = match (header.hasGenotypingData(), separators.next()) {
            (true, Some(i)) => i,
            (false, None) => line.len(),
            _ => return None,
        };
        let qual = &line[a+1..b];
        if qual != "." {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|x| x.is_ascii_digit());
            if qual.len() > 24 { return None; }
            match qual.split_once('.') {
                Some((i, f)) if digits(i) && digits(f) => {}
                None if digits(qual) => {}
                _ => return None,
            }
        }
        if !matches!(&line[b+1..c], "PASS" | ".") { return None; }
        let info = &line[c+1..d];
        if info.is_empty() || memchr::memchr2(b' ', b'\t', info.as_bytes()).is_some()
            || info.contains("END") { return None; }
        let (len, start, end) = VCFPlainSite::checked_locus(&line[..a], false)?;
        self.source.codec.advanceValidatedReference();
        Some(self.position(&line[..len], start, end))
    }
}
impl FeatureCodec for PositionCodec {
    type Record = Position;
    type Header = Arc<VCFHeader>;
    type Source<R: io::Read> = <VCFCodec as FeatureCodec>::Source<R>;
    type IndexableSource<R: io::Read> = <VCFCodec as FeatureCodec>::IndexableSource<R>;
    fn getFeatureType(&self) -> &'static str { self.source.getFeatureType() }
    fn canDecode(&self, path: &str) -> bool { self.source.canDecode(path) }
    fn getTabixFormat(&self) -> Result<TabixFormat, TribbleException> {
        FeatureCodec::getTabixFormat(&self.source)
    }
}
impl AsciiFeatureCodec for PositionCodec {
    fn decodeIterator(&mut self, source: &mut dyn LineIterator)
        -> io::Result<Option<Self::Record>> {
        self.decodeLine(&source.nextLine()?)
    }
    fn readActualHeader(&mut self, lines: &mut dyn LineIterator)
        -> io::Result<Option<Self::Header>> {
        AsciiFeatureCodec::readActualHeader(&mut self.source, lines)
    }
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<Position>> {
        if let Some(position) = self.checked(line) { return Ok(Some(position)); }
        let row = self.source.decodeLine(line)?;
        Ok(row.map(|r| self.position(r.getContig().unwrap_or(""), r.getStart(), r.getEnd())))
    }
    fn decodeIndexedBlock(
        &mut self,
        line: &mut String,
        (contig_len, suffix, start, end): (usize, usize, i32, i32),
    ) -> io::Result<Option<Position>> {
        // The ordinary block decoder would copy this line and its sample
        // name only for the position reader to discard them immediately.
        if self.source.indexed_block(line, contig_len, suffix).is_some() {
            return Ok(Some(self.position(&line[..contig_len], start, end)));
        }
        self.decodeLine(line)
    }
    fn decodeLineBuffer(&mut self, line: &mut String) -> io::Result<Option<Position>> {
        self.decodeLine(line)
    }
}
