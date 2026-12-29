//! Coordinate-sorted BAM indexes with a configurable CSI bin hierarchy.
//!
//! File positions are opaque to the index. A BGZF buffer reports virtual
//! addresses, whereas a plain buffer reports byte offsets. In both cases the
//! saved positions are returned unchanged to the same buffer. Chunk bounds
//! and bin offsets are separate virtual addresses in the indexed BAM.
#![allow(non_snake_case)]

use super::{
    abstract_bam_file_index::damaged_count,
    seekablestream::{SeekablePathStream, SeekableStream},
    util::{heap_limit, input_warnings},
    AbstractBAMFileIndex, BAMFileConstants as Constants, BAMFileSpan, BAMIndex, BAMIndexContent,
    BAMIndexError as Error, BAMIndexMetaData, Bin, BinList, BinWithOffset,
    BinningIndexContentBinList, BrowseableBAMIndex, CandidateBins, Chunk,
    GenomicIndexUtil as Genomic, IndexFileBuffer, IndexFileBufferFactory as Buffers,
    IndexStreamBuffer, LinearIndex, SAMException, SAMSequenceDictionary,
};
use std::{collections::BTreeMap, io, path::Path};

type Result<T> = std::result::Result<T, Error>;

/// The CSI variant of the populated bin list. Only bins present in the
/// index occupy memory, including those with no chunks in the query region.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CSIIndexBinList {
    bins: BTreeMap<i32, BinWithOffset>,
    pub numberOfNonNullBins: i32,
    pub maxBinNumber: i32,
}

impl CSIIndexBinList {
    pub fn getBin(&self, number: i32) -> Result<Option<&BinWithOffset>> {
        if number < 0 {
            return Err(index_error(number, self.maxBinNumber.wrapping_add(1)));
        }
        Ok(self.bins.get(&number))
    }
    pub const fn getNumberOfNonNullBins(&self) -> i32 {
        self.numberOfNonNullBins
    }
    pub fn iterator(&self) -> impl Iterator<Item = &BinWithOffset> {
        self.bins.values()
    }
}
impl<'a> IntoIterator for &'a CSIIndexBinList {
    type Item = &'a BinWithOffset;
    type IntoIter = std::collections::btree_map::Values<'a, i32, BinWithOffset>;
    fn into_iter(self) -> Self::IntoIter {
        self.bins.values()
    }
}

/// Per-reference CSI query results. The populated bins retain their
/// individual lower offsets. CSI has no separate linear index.
#[derive(Clone, Debug)]
pub struct CSIIndexContent {
    reference: i32,
    bins: CSIIndexBinList,
    metadata: BAMIndexMetaData,
}
impl CSIIndexContent {
    pub const fn getReferenceSequence(&self) -> i32 {
        self.reference
    }
    pub const fn getBins(&self) -> &CSIIndexBinList {
        &self.bins
    }
    pub const fn getNumberOfNonNullBins(&self) -> i32 {
        self.bins.numberOfNonNullBins
    }
    pub fn containsBin(&self, bin: &Bin) -> Result<bool> {
        Ok(self.bins.getBin(bin.getBinNumber())?.is_some())
    }
    pub const fn getMetaData(&self) -> Option<&BAMIndexMetaData> {
        Some(&self.metadata)
    }
    pub const fn getLinearIndex(&self) -> Option<&LinearIndex> {
        None
    }
    pub const fn getLinearIndexOrNull(&self) -> Option<&LinearIndex> {
        None
    }
    pub fn getAllChunks(&self) -> Vec<Chunk> {
        self.bins
            .iterator()
            .flat_map(|b| b.getChunkList())
            .copied()
            .collect()
    }
    /// Adapt to APIs accepting plain BAM bins. The result drops CSI lower
    /// offsets and allocates one slot for each possible bin of this contig.
    pub fn toBAMIndexContent(&self) -> Result<BAMIndexContent> {
        let length = self.bins.maxBinNumber.saturating_add(1);
        heap_limit::check_list(length)?;
        let length = length as usize;
        let mut bins = Vec::new();
        bins.try_reserve_exact(length)
            .map_err(|_| Error::IllegalArgument(format!("Cannot allocate {length} bin slots")))?;
        bins.resize_with(length, || None);
        for (&number, bin) in &self.bins.bins {
            let slot = bins
                .get_mut(number as usize)
                .ok_or_else(|| index_error(number, length as i32))?;
            *slot = Some(Box::new(Bin::clone(bin)));
        }
        let bins = BinningIndexContentBinList::from_sparse(bins, self.bins.numberOfNonNullBins);
        Ok(BAMIndexContent::new(
            self.reference,
            bins,
            self.metadata,
            None,
        ))
    }
}

fn index_error(index: i32, length: i32) -> Error {
    Error::Index(format!("Index {index} out of bounds for length {length}"))
}
fn sam(message: impl Into<String>) -> Error {
    SAMException::withMessage(message).into()
}
fn invalid(message: impl Into<String>) -> Error {
    Error::IllegalArgument(message.into())
}
fn bin_text(bin: &Bin, with_offset: bool) -> String {
    let name = if with_offset { "BinWithOffset" } else { "Bin" };
    format!("htsjdk.samtools.{name}@{:x}", bin.hashCode())
}

// IndexStreamBuffer preserves HTSJDK's signed int position conversion.
// The optional raw-stream adapter retains the stream's full byte address.
struct Raw64<S>(S);
impl<S: SeekableStream> IndexFileBuffer for Raw64<S> {
    fn readBytes(&mut self, data: &mut [u8]) -> io::Result<()> {
        IndexStreamBuffer::new(&mut self.0).readBytes(data)
    }
    fn skipBytes(&mut self, count: i32) -> io::Result<()> {
        IndexStreamBuffer::new(&mut self.0).skipBytes(count)
    }
    fn position(&self) -> io::Result<i64> {
        self.0.position()
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.0.seek(position)
    }
    fn close(&mut self) -> io::Result<()> {
        self.0.close()
    }
}

pub struct CSIIndex<'a> {
    buffer: Box<dyn IndexFileBuffer + 'a>,
    dictionary: Option<SAMSequenceDictionary>,
    depth: i32,
    shift: i32,
    aux: Vec<u8>,
    source: String,
    references: i32,
    metadata_start: i64,
    offsets: BTreeMap<i32, i64>,
}
impl<'a> CSIIndex<'a> {
    /// The path constructor uses a seekable path stream, as in HTSJDK.
    pub fn new(path: impl AsRef<Path>, dictionary: Option<&SAMSequenceDictionary>) -> Result<Self> {
        Self::fromSeekable(SeekablePathStream::new(path)?, dictionary)
    }
    /// Compressed inputs always use a BGZF buffer, irrespective of mapping.
    pub fn withMemoryMapping(
        path: impl AsRef<Path>,
        dictionary: Option<&SAMSequenceDictionary>,
        enableMemoryMapping: bool,
    ) -> Result<Self> {
        let path = path.as_ref();
        let buffer = Buffers::getBuffer(path, enableMemoryMapping)?;
        Self::fromBuffer(
            buffer,
            path.file_name().and_then(|s| s.to_str()),
            dictionary,
        )
    }
    pub fn fromSeekable(
        stream: impl SeekableStream + 'a,
        dictionary: Option<&SAMSequenceDictionary>,
    ) -> Result<Self> {
        let source = stream.getSource().map(str::to_owned);
        Self::fromBuffer(
            Buffers::getBufferFromSeekable(stream)?,
            source.as_deref(),
            dictionary,
        )
    }
    /// For an uncompressed index larger than 2 GiB, opt into wide byte
    /// addresses. Use fromSeekable for BGZF and for Java-compatible raw I/O.
    pub fn fromRawSeekable64(
        stream: impl SeekableStream + 'a,
        dictionary: Option<&SAMSequenceDictionary>,
    ) -> Result<Self> {
        let source = stream.getSource().map(str::to_owned);
        Self::fromBuffer(Box::new(Raw64(stream)), source.as_deref(), dictionary)
    }
    pub fn fromBuffer(
        buffer: Box<dyn IndexFileBuffer + 'a>,
        source: Option<&str>,
        dictionary: Option<&SAMSequenceDictionary>,
    ) -> Result<Self> {
        let mut result = Self {
            buffer,
            dictionary: dictionary.cloned(),
            depth: 0,
            shift: 0,
            aux: Vec::new(),
            source: source.unwrap_or("The index").to_owned(),
            references: 0,
            metadata_start: 0,
            offsets: BTreeMap::new(),
        };
        result.verifyIndexMagicNumber(source)?;
        result.initParameters()?;
        Ok(result)
    }
    pub fn close(&mut self) -> Result<()> {
        Ok(self.buffer.close()?)
    }
    pub fn verifyIndexMagicNumber(&mut self, source: Option<&str>) -> Result<()> {
        if self.position()? != i64::from(Constants::CSI_MAGIC_OFFSET) {
            self.seek(0)?;
        }
        let mut magic = [0; 4];
        self.readBytes(&mut magic)?;
        if magic != Constants::CSI_INDEX_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Invalid file header in BAM CSI index {}: {}",
                    source.unwrap_or("null"),
                    String::from_utf8_lossy(&magic)
                ),
            )
            .into());
        }
        Ok(())
    }
    pub fn initParameters(&mut self) -> Result<()> {
        let offset = i64::from(Constants::CSI_MINSHIFT_OFFSET);
        if self.position()? != offset {
            self.seek(offset)?;
        }
        let shift = self.readInteger()?;
        let stored_depth = self.readInteger()?;
        // HTSJDK takes any numbers here, and calculates with what is left of them in an int.
        if !(0..=9).contains(&stored_depth) || !(0..=62 - 3 * stored_depth).contains(&shift) {
            input_warnings::warn(
                &self.source,
                "states an impossible size of its bins. It is probably damaged, and records can be missing.",
            );
        }
        let offset = i64::from(Constants::CSI_AUXDATA_OFFSET);
        if self.position()? != offset {
            self.seek(offset)?;
        }
        let size = self.readInteger()?;
        if size < 0 {
            return Err(Error::NegativeArraySize(size));
        }
        heap_limit::check(size as usize)?;
        let mut aux = vec![0; size as usize];
        self.readBytes(&mut aux)?;
        let refs = self.readInteger()?;
        if refs == i32::MAX {
            return Err(Error::NegativeArraySize(i32::MIN));
        }
        // The sequence cursor array has n_ref + 1 entries. A corrupt
        // n_ref of -1 thus survives construction with an empty cache.
        if refs < -1 {
            return Err(Error::NegativeArraySize(refs + 1));
        }
        let metadata_start = self.position()?;
        self.shift = shift;
        self.depth = stored_depth.wrapping_add(1);
        self.aux = aux;
        self.references = refs;
        self.metadata_start = metadata_start;
        self.offsets.clear();
        self.offsets.insert(0, metadata_start);
        Ok(())
    }
    pub const fn getBinDepth(&self) -> i32 {
        self.depth
    }
    pub const fn getMinShift(&self) -> i32 {
        self.shift
    }
    pub const fn getMaxBins(&self) -> i32 {
        1i32.wrapping_shl(self.depth.wrapping_mul(3) as u32)
            .wrapping_sub(1)
            / 7
    }
    /// Preserve Java's int shift, including its masking and sign bit.
    pub const fn getMaxSpan(&self) -> i32 {
        1i32.wrapping_shl(
            self.shift
                .wrapping_add(self.depth.wrapping_sub(1).wrapping_mul(3)) as u32,
        )
    }
    /// Full coordinate span before narrowing to the Java int representation.
    pub const fn getMaxSpan64(&self) -> i64 {
        1i64.wrapping_shl(
            self.shift
                .wrapping_add(self.depth.wrapping_sub(1).wrapping_mul(3)) as u32,
        )
    }
    pub fn getAuxData(&self) -> &[u8] {
        &self.aux
    }
    pub fn getAuxDataMut(&mut self) -> &mut [u8] {
        &mut self.aux
    }
    pub const fn getNumberOfReferences(&self) -> i32 {
        self.references
    }
    pub fn getBamDictionary(&self) -> Option<&SAMSequenceDictionary> {
        self.dictionary.as_ref()
    }
    /// The inherited static helpers describe the fixed BAI layout.
    pub const fn getNumIndexLevels() -> i32 {
        AbstractBAMFileIndex::getNumIndexLevels()
    }
    pub fn getFirstBinInLevel(level: i32) -> Result<i32> {
        AbstractBAMFileIndex::getFirstBinInLevel(level)
    }
    pub const fn getMaxAddressibleGenomicLocation(&self) -> i32 {
        Genomic::BIN_GENOMIC_SPAN
    }
    pub fn getLevelSize(&self, level: i32) -> Result<i32> {
        if level >= self.depth {
            return Err(sam(format!(
                "Level number ({level}) is greater than or equal to maximum ({}).",
                self.depth
            )));
        }
        Ok(1i32.wrapping_shl(level.wrapping_mul(3) as u32))
    }
    pub fn getFirstBinInLevelForCSI(&self, level: i32) -> Result<i32> {
        Ok(self.getLevelSize(level)?.wrapping_sub(1) / 7)
    }
    fn validate_bin(&self, bin: Option<&Bin>, property: &str, with_offset: bool) -> Result<i32> {
        let Some(bin) = bin else {
            return Err(sam(format!(
                "Tried to get {property} for invalid bin: null"
            )));
        };
        let number = bin.getBinNumber();
        if number > self.getMaxBins() {
            return Err(sam(format!(
                "Tried to get {property} for invalid bin: {}",
                bin_text(bin, with_offset)
            )));
        }
        Ok(number)
    }
    pub fn getLevelForBin(&self, bin: &Bin) -> Result<i32> {
        self.getLevelForOptionalBin(Some(bin))
    }
    pub fn getLevelForOptionalBin(&self, bin: Option<&Bin>) -> Result<i32> {
        self.level_for_bin(bin, false)
    }
    fn level_for_bin(&self, bin: Option<&Bin>, with_offset: bool) -> Result<i32> {
        let number = self.validate_bin(bin, "level", with_offset)?;
        for level in (0..self.depth).rev() {
            if number >= self.getFirstBinInLevelForCSI(level)? {
                return Ok(level);
            }
        }
        Err(sam(format!(
            "Unable to find correct level for bin: {}",
            bin.map_or_else(|| "null".to_owned(), |b| bin_text(b, with_offset))
        )))
    }
    fn locus(&self, bin: Option<&Bin>, first: bool) -> Result<i32> {
        let number =
            self.validate_bin(bin, if first { "first locus" } else { "last locus" }, false)?;
        let level = self.getLevelForOptionalBin(bin)?;
        let index = number.wrapping_sub(self.getFirstBinInLevelForCSI(level)?);
        let width = self.getMaxSpan() / self.getLevelSize(level)?;
        Ok(index
            .wrapping_add(i32::from(!first))
            .wrapping_mul(width)
            .wrapping_add(i32::from(first)))
    }
    pub fn getFirstLocusInBin(&self, bin: &Bin) -> Result<i32> {
        self.locus(Some(bin), true)
    }
    pub fn getLastLocusInBin(&self, bin: &Bin) -> Result<i32> {
        self.locus(Some(bin), false)
    }
    pub fn getFirstLocusInOptionalBin(&self, bin: Option<&Bin>) -> Result<i32> {
        self.locus(bin, true)
    }
    pub fn getLastLocusInOptionalBin(&self, bin: Option<&Bin>) -> Result<i32> {
        self.locus(bin, false)
    }
    /// Inclusive one-based coordinates without int truncation.
    pub fn getFirstLocusInBin64(&self, bin: &Bin) -> Result<i64> {
        let level = self.getLevelForBin(bin)?;
        let index = bin.getBinNumber() - self.getFirstBinInLevelForCSI(level)?;
        Ok(i64::from(index) * (self.getMaxSpan64() / i64::from(self.getLevelSize(level)?)) + 1)
    }
    pub fn getLastLocusInBin64(&self, bin: &Bin) -> Result<i64> {
        let level = self.getLevelForBin(bin)?;
        let index = bin.getBinNumber() - self.getFirstBinInLevelForCSI(level)?;
        i64::from(index + 1)
            .checked_mul(self.getMaxSpan64() / i64::from(self.getLevelSize(level)?))
            .ok_or_else(|| invalid("CSI bin exceeds the signed long coordinate range"))
    }
    pub fn getParentBinNumber(&self, number: i32) -> Result<i32> {
        if number >= self.getMaxBins() {
            return Err(sam(format!(
                "Tried to get parent bin for invalid bin ({number})."
            )));
        }
        Ok(if number == 0 {
            0
        } else {
            number.wrapping_sub(1) >> 3
        })
    }
    pub fn getParentBinNumberForBin(&self, bin: Option<&Bin>) -> Result<i32> {
        let bin = bin.ok_or_else(|| sam("Tried to get parent bin for null bin."))?;
        self.getParentBinNumber(bin.getBinNumber())
    }

    fn candidates(&self, start: i32, end: i32) -> Result<Option<CandidateBins>> {
        Genomic::regionToBinsWithParameters(start, end, self.shift, self.depth)
            .map_err(Error::BitIndex)
    }
    pub fn getBinsOverlapping(&self, reference: i32, start: i32, end: i32) -> Option<BinList> {
        self.candidates(start, end)
            .ok()
            .flatten()
            .map(|bins| BinList::new(reference, bins))
    }
    fn max_for_reference(&self, reference: i32) -> Result<i32> {
        if let Some(seq) = self
            .dictionary
            .as_ref()
            .and_then(|d| d.getSequenceByIndex(reference))
        {
            // An impossible depth leaves the maximum, as for a contig that the header lacks.
            if let Ok(first) = self.getFirstBinInLevelForCSI(self.depth.wrapping_sub(1)) {
                let bins = seq.getSequenceLength().wrapping_shr(self.shift as u32);
                return Ok(first.wrapping_add(bins));
            }
        }
        Ok(self.getMaxBins())
    }
    pub fn readBytes(&mut self, bytes: &mut [u8]) -> Result<()> {
        Ok(self.buffer.readBytes(bytes)?)
    }
    pub fn readInteger(&mut self) -> Result<i32> {
        Ok(self.buffer.readInteger()?)
    }
    pub fn readLong(&mut self) -> Result<i64> {
        Ok(self.buffer.readLong()?)
    }
    pub fn skipBytes(&mut self, count: i32) -> Result<()> {
        Ok(self.buffer.skipBytes(count)?)
    }
    pub fn seek(&mut self, position: i64) -> Result<()> {
        Ok(self.buffer.seek(position)?)
    }
    pub fn position(&self) -> Result<i64> {
        Ok(self.buffer.position()?)
    }
    pub fn readChunks(&mut self, count: i32, chunks: &mut Vec<Chunk>) -> Result<()> {
        for _ in 0..count {
            let start = self.readLong()?;
            let end = self.readLong()?;
            chunks.push(Chunk::new(start, end));
        }
        Ok(())
    }
    /// HTSJDK multiplies in an int. The streams skip nothing for a negative number.
    fn skip_chunks(&mut self, count: i32) -> Result<()> {
        let size = count.checked_mul(Constants::CSI_CHUNK_SIZE);
        if size.is_none_or(|n| n < 0) {
            damaged_count(&self.source);
        }
        self.skipBytes(count.wrapping_mul(Constants::CSI_CHUNK_SIZE))
    }
    fn bin_count(&mut self) -> Result<i32> {
        let count = self.readInteger()?;
        if count < 0 {
            damaged_count(&self.source);
        }
        Ok(count)
    }
    fn skip_reference(&mut self, last: &mut i64) -> Result<()> {
        for _ in 0..self.bin_count()? {
            let number = self.readInteger()?;
            let offset = self.readLong()?;
            // samtools writes no offset for the metadata bin. With this zero HTSJDK looks for the
            // unmapped reads in the header of the BAM file, and fails.
            if offset != 0 || number != self.getMaxBins().wrapping_add(1) {
                *last = offset;
            }
            let chunks = self.readInteger()?;
            self.skip_chunks(chunks)?;
        }
        Ok(())
    }
    /// Cache the buffer's opaque positions, including the optional trailing
    /// no-coordinate count at sequence index n_ref.
    pub fn skipToSequence(&mut self, index: i32) -> Result<()> {
        if index > self.references {
            return Err(sam(format!(
                "Sequence index ({index}) is greater than maximum ({}).",
                self.references
            )));
        }
        if index < 0 {
            return Err(index_error(index, self.references + 1));
        }
        let (first, position) = self
            .offsets
            .range(..=index)
            .next_back()
            .map(|(&i, &offset)| (i, offset))
            .unwrap_or((0, self.metadata_start));
        if self.position()? != position {
            self.seek(position)?;
        }
        let mut last = -1;
        for i in first..index {
            self.skip_reference(&mut last)?;
            let offset = self.position()?;
            self.offsets.insert(i + 1, offset);
        }
        Ok(())
    }
    // Rewinding to metadata is independent of validating a sequence ID.
    fn rewind_metadata(&mut self) -> Result<()> {
        if self.metadata_start > 0 && self.position()? != self.metadata_start {
            self.seek(self.metadata_start)?;
        }
        Ok(())
    }
    /// The Java method returns the last l_offset read, also the zero of a
    /// trailing metadata bin, which this one leaves out.
    pub fn getStartOfLastLinearBin(&mut self) -> Result<i64> {
        self.rewind_metadata()?;
        let mut last = -1;
        for _ in 0..self.references {
            self.skip_reference(&mut last)?;
        }
        Ok(last)
    }
    pub fn getNoCoordinateCount(&mut self) -> Result<Option<i64>> {
        if self.references < 0 {
            self.rewind_metadata()?;
        }
        self.skipToSequence(self.references)?;
        Ok(self.readLong().ok())
    }
    pub fn getMetaData(&mut self, reference: i32) -> Result<Option<BAMIndexMetaData>> {
        // Java rewinds before checking the reference. Valid calls can
        // still seek directly to the cached position of the requested bin.
        if reference < 0 || reference >= self.references {
            self.rewind_metadata()?;
        }
        if reference >= self.references {
            return Ok(None);
        }
        self.skipToSequence(reference)?;
        let mut chunks = Vec::new();
        for _ in 0..self.readInteger()? {
            let number = self.readInteger()?;
            self.readLong()?;
            let count = self.readInteger()?;
            if number == self.getMaxBins().wrapping_add(1) {
                self.readChunks(count, &mut chunks)?;
            } else {
                self.skip_chunks(count)?;
            }
        }
        Ok(Some(BAMIndexMetaData::fromChunks(Some(&chunks))?))
    }
    pub fn getQueryResults(&mut self, reference: i32) -> Result<Option<CSIIndexContent>> {
        self.query(reference, 1, -1)
    }
    /// Coordinates are one-based and inclusive. Nonmatching bins retain
    /// their l_offset and an initialized empty list of chunks, for use when
    /// finding the nearest preceding bin.
    pub fn query(
        &mut self,
        reference: i32,
        start: i32,
        end: i32,
    ) -> Result<Option<CSIIndexContent>> {
        // An out-of-range high reference skips interval validation. For a
        // negative reference an empty region takes precedence over the
        // sequence-index exception. Both paths leave Java at metadata.
        let region = if reference >= self.references {
            Ok(None)
        } else {
            self.candidates(start, end)
        };
        if reference < 0 || !matches!(&region, Ok(Some(_))) {
            self.rewind_metadata()?;
        }
        let Some(region) = region? else {
            return Ok(None);
        };
        self.skipToSequence(reference)?;
        let count = self.readInteger()?;
        let max = self.max_for_reference(reference)?;
        let capacity = max.wrapping_add(1);
        if capacity < 0 {
            return Err(Error::NegativeArraySize(capacity));
        }
        let mut bins = BTreeMap::new();
        let mut meta_seen = false;
        let mut meta = Vec::new();
        for _ in 0..count {
            let number = self.readInteger()?;
            let offset = self.readLong()?;
            let n = self.readInteger()?;
            let mut chunks = Vec::new();
            if region.get(number).map_err(Error::BitIndex)? {
                if n < 0 {
                    return Err(invalid(format!("Illegal Capacity: {n}")));
                }
                heap_limit::check_list(n)?;
                self.readChunks(n, &mut chunks)?;
            } else if number == self.getMaxBins().wrapping_add(1) {
                self.readChunks(n, &mut meta)?;
                meta_seen = true;
                continue;
            } else {
                self.skip_chunks(n)?;
            }
            if number >= capacity {
                return Err(index_error(number, capacity));
            }
            let mut bin = BinWithOffset::new(reference, number, offset);
            bin.setChunkList(Some(chunks));
            bins.insert(number, bin);
        }
        let bins = CSIIndexBinList {
            bins,
            numberOfNonNullBins: count - i32::from(meta_seen),
            maxBinNumber: max,
        };
        Ok(Some(CSIIndexContent {
            reference,
            bins,
            metadata: BAMIndexMetaData::fromChunks(Some(&meta))?,
        }))
    }
    pub fn getSpanOverlapping(
        &mut self,
        reference: i32,
        start: i32,
        end: i32,
    ) -> Result<Option<BAMFileSpan>> {
        let Some(content) = self.query(reference, start, end)? else {
            return Ok(None);
        };
        let first = self.getFirstBinInLevelForCSI(self.depth.wrapping_sub(1))?;
        // A query for a whole contig starts at 0. HTSJDK then takes the offset of the bin before the
        // first one, the last of the level above, and leaves out the records before that offset.
        let mut target = first.wrapping_add((start.max(1) - 1).wrapping_shr(self.shift as u32));
        let minimum = loop {
            if let Some(bin) = content.bins.getBin(target)? {
                break bin.getlOffset();
            }
            if target == 0 {
                break 0;
            }
            let parent = self.getParentBinNumber(target)?;
            let leftmost = (parent << 3) + 1;
            target = if target > leftmost {
                target - 1
            } else {
                parent
            };
        };
        Self::span(content.getAllChunks(), minimum).map(Some)
    }
    fn span(mut chunks: Vec<Chunk>, minimum: i64) -> Result<BAMFileSpan> {
        Chunk::optimizeChunkList(&mut chunks, minimum).map(BAMFileSpan::fromChunks)
    }
    /// A plain candidate bin carries no offset. Use
    /// getSpanOverlappingBinWithOffset for a populated CSI bin.
    pub fn getSpanOverlappingBin(&mut self, bin: Option<&Bin>) -> Result<Option<BAMFileSpan>> {
        let Some(bin) = bin else {
            return Ok(None);
        };
        self.span_for_bin(bin, None)
    }
    pub fn getSpanOverlappingBinWithOffset(
        &mut self,
        bin: Option<&BinWithOffset>,
    ) -> Result<Option<BAMFileSpan>> {
        let Some(bin) = bin else {
            return Ok(None);
        };
        self.span_for_bin(bin, Some(bin.getlOffset()))
    }
    fn span_for_bin(&mut self, bin: &Bin, minimum: Option<i64>) -> Result<Option<BAMFileSpan>> {
        let Some(content) = self.getQueryResults(bin.getReferenceSequence())? else {
            return Ok(None);
        };
        let level = self.level_for_bin(Some(bin), minimum.is_some())?;
        let start = self.getFirstLocusInBin(bin)?;
        let mut chunks = Vec::new();
        let mut add = |number| -> Result<()> {
            if let Some(current) = content.bins.getBin(number)? {
                chunks.extend_from_slice(current.getChunkList());
            }
            Ok(())
        };
        add(bin.getBinNumber())?;
        for ancestor in (0..level).rev() {
            let first = self.getFirstBinInLevelForCSI(ancestor)?;
            let width = self.getMaxSpan() / self.getLevelSize(ancestor)?;
            let relative = start
                .checked_div(width)
                .ok_or_else(|| invalid("/ by zero"))?;
            add(relative.wrapping_add(first))?;
        }
        Self::span(chunks, minimum.unwrap_or_default()).map(Some)
    }
}
impl BAMIndex for CSIIndex<'_> {
    fn getSpanOverlapping(
        &mut self,
        reference: i32,
        start: i32,
        end: i32,
    ) -> Result<Option<BAMFileSpan>> {
        Self::getSpanOverlapping(self, reference, start, end)
    }
    fn getStartOfLastLinearBin(&mut self) -> Result<i64> {
        Self::getStartOfLastLinearBin(self)
    }
    fn getMetaData(&mut self, reference: i32) -> Result<Option<BAMIndexMetaData>> {
        Self::getMetaData(self, reference)
    }
    fn close(&mut self) -> Result<()> {
        Self::close(self)
    }
}
impl BrowseableBAMIndex for CSIIndex<'_> {
    fn getLevelSize(&self, levelNumber: i32) -> Result<i32> {
        Self::getLevelSize(self, levelNumber)
    }
    fn getLevelForBin(&self, bin: &Bin) -> Result<i32> {
        Self::getLevelForBin(self, bin)
    }
    fn getFirstLocusInBin(&self, bin: &Bin) -> Result<i32> {
        Self::getFirstLocusInBin(self, bin)
    }
    fn getLastLocusInBin(&self, bin: &Bin) -> Result<i32> {
        Self::getLastLocusInBin(self, bin)
    }
    fn getBinsOverlapping(&self, reference: i32, start: i32, end: i32) -> Option<BinList> {
        Self::getBinsOverlapping(self, reference, start, end)
    }
    fn getSpanOverlappingBin(&mut self, bin: Option<&Bin>) -> Result<Option<BAMFileSpan>> {
        Self::getSpanOverlappingBin(self, bin)
    }
}
