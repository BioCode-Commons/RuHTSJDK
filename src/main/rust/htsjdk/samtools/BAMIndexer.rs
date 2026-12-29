/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! Incremental BAI creation from coordinate-ordered records with BAM spans.
//! Records without positions contribute only to the final unplaced count.
#![allow(non_snake_case)]
use super::{BAMFileSpan, SAMFileSource, SAMFileSpan};
use super::{
    BAMIndexContent, BAMIndexMetaData, BinaryBAMIndexWriter, BinningIndexBuilder, Chunk,
    FeatureToBeIndexed, SAMException, SAMFileHeader, SAMRecord, SAMRecordError, SortOrder,
};
use std::{
    borrow::Borrow,
    collections::HashMap,
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
};

/// The exception of a getter of the record, which HTSJDK does not wrap.
fn record_failure(error: SAMRecordError) -> SAMException {
    SAMException::withOptionalMessageAndCause(error.getMessageOrNull(), None)
        .ofClass(error.className())
}

/// HTSJDK indexes its arrays of bins and windows without a check.
fn index_failure(message: String) -> SAMException {
    SAMException::withClassName("java.lang.ArrayIndexOutOfBoundsException", message)
}

/// A single-record BAM span with Java-style shared chunk identity.
///
/// The indexer can extend the end of a previous record's span as it coalesces
/// chunks. Clones of this span see that mutation. Use a separate span per
/// independent indexer, or use ordinary BAMFileSpan for value semantics.
/// Attach via SAMFileSource::withSpan and retrieve via `getSpan::<SharedBAMFileSpan>()`.
#[derive(Clone, Debug, Default)]
pub struct SharedBAMFileSpan {
    chunk: Option<Arc<Mutex<Chunk>>>,
}
impl SharedBAMFileSpan {
    pub fn fromChunk(chunk: Chunk) -> Self {
        Self {
            chunk: Some(Arc::new(Mutex::new(chunk))),
        }
    }
    pub fn getSingleChunk(&self) -> Result<Chunk, String> {
        self.chunk
            .as_ref()
            .map(|c| *c.lock().unwrap_or_else(|e| e.into_inner()))
            .ok_or_else(|| "Expecting a single chunk for span. Found 0".into())
    }
    pub fn snapshot(&self) -> BAMFileSpan {
        self.getSingleChunk()
            .map(BAMFileSpan::fromChunk)
            .unwrap_or_default()
    }
    pub fn sharesChunkWith(&self, other: &Self) -> bool {
        matches!((&self.chunk,&other.chunk),(Some(a),Some(b)) if Arc::ptr_eq(a,b))
    }
    fn extendTo(&self, end: i64) {
        if let Some(chunk) = &self.chunk {
            chunk
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .setChunkEnd(end);
        }
    }
    pub(super) fn sourceChunk(source: &SAMFileSource) -> Option<Result<Chunk, String>> {
        if let Some(shared) = source.getSpan::<Self>() {
            return Some(shared.getSingleChunk());
        }
        source
            .getFilePointer()
            .map(|span| span.getSingleChunk().copied())
    }
}
impl SAMFileSpan for SharedBAMFileSpan {
    fn getContentsFollowing(&self) -> Result<Self, String> {
        let tail = self.snapshot().getContentsFollowing()?;
        Ok(Self::fromChunk(*tail.getSingleChunk()?))
    }
    fn removeContentsBefore(&self, span: Option<&Self>) -> Result<Self, String> {
        let Some(before) = span.filter(|s| !s.isEmpty()) else {
            return Ok(self.clone());
        };
        let trimmed = self
            .snapshot()
            .removeContentsBefore(Some(&before.snapshot()))?;
        Ok(trimmed
            .getChunks()
            .first()
            .copied()
            .map(Self::fromChunk)
            .unwrap_or_default())
    }
    fn isEmpty(&self) -> bool {
        self.chunk.is_none()
    }
}

// Equivalence: EQH-INDEX-PROJECTION
/// What an index needs of a record, with its place in the file. Mapped records that lie in one
/// inflated block can come without the rest of the record.
pub struct BAMIndexInput(IndexInput);
enum IndexInput {
    Full(Box<SAMRecord>),
    Mapped {
        reference: i32,
        start: i32,
        end: i32,
        chunk: Chunk,
    },
}

impl BAMIndexInput {
    pub(super) fn full(record: SAMRecord) -> Self {
        Self(IndexInput::Full(Box::new(record)))
    }
    pub(super) fn mapped(reference: i32, start: i32, end: i32, chunk: Chunk) -> Self {
        Self(IndexInput::Mapped {
            reference,
            start,
            end,
            chunk,
        })
    }
    #[cfg(test)]
    pub(super) fn is_mapped(&self) -> bool {
        matches!(self.0, IndexInput::Mapped { .. })
    }
    pub(super) fn reference(&self) -> Option<i32> {
        match &self.0 {
            IndexInput::Full(record) => record.getReferenceIndex().ok(),
            IndexInput::Mapped { reference, .. } => Some(*reference),
        }
    }
    pub fn offsets(&self) -> Option<(i64, i64)> {
        match &self.0 {
            IndexInput::Full(record) => {
                let span = record.getFileSource()?.getFilePointer()?;
                Some((
                    span.getFirstOffset(),
                    span.getChunks().first().map_or(0, Chunk::getChunkEnd),
                ))
            }
            IndexInput::Mapped { chunk, .. } => Some((chunk.getChunkStart(), chunk.getChunkEnd())),
        }
    }
}

struct Alignment {
    start: i32,
    end: i32,
    bin: i32,
    chunk: Chunk,
}
impl FeatureToBeIndexed for Alignment {
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
    fn getIndexingBin(&self) -> Option<i32> {
        Some(self.bin)
    }
    fn getChunk(&self) -> Chunk {
        self.chunk
    }
}
pub struct BAMIndexer<'a> {
    output: BinaryBAMIndexWriter<'a>,
    lengths: Vec<i32>,
    current: i32,
    builder: Option<BinningIndexBuilder>,
    stats: BAMIndexMetaData,
    aliases: HashMap<i32, Vec<(usize, SharedBAMFileSpan)>>,
    fill: bool,
}
impl<'a> BAMIndexer<'a> {
    pub fn new(output: impl Write + 'a, header: &SAMFileHeader) -> Result<Self, SAMException> {
        Self::withOptions(output, header, true)
    }
    pub fn withOptions(
        output: impl Write + 'a,
        header: &SAMFileHeader,
        fillInUninitializedValues: bool,
    ) -> Result<Self, SAMException> {
        Self::init(header, fillInUninitializedValues, |count| {
            BinaryBAMIndexWriter::new(count, output)
        })
    }
    pub fn fromFile(
        output: impl AsRef<Path>,
        header: &SAMFileHeader,
    ) -> Result<Self, SAMException> {
        Self::init(header, true, |count| {
            BinaryBAMIndexWriter::fromFile(count, output)
        })
    }
    fn init(
        header: &SAMFileHeader,
        fill: bool,
        writer: impl FnOnce(i32) -> Result<BinaryBAMIndexWriter<'a>, SAMException>,
    ) -> Result<Self, SAMException> {
        match header.getSortOrder(){
            SortOrder::coordinate=>{},
            SortOrder::unsorted=>super::util::Log::getInstance("BAMIndexer").warn(["For indexing, the BAM file is required to be coordinate sorted. Attempting to index \"unsorted\" BAM file."]),
            _=>return Err(SAMException::withMessage("Indexing requires a coordinate-sorted input BAM.")),
        }
        let dictionary = header.getSequenceDictionary();
        let lengths = dictionary
            .getSequences()
            .iter()
            .map(|s| s.getSequenceLength())
            .collect();
        Ok(Self {
            output: writer(dictionary.size())?,
            lengths,
            current: 0,
            builder: None,
            stats: BAMIndexMetaData::new(),
            aliases: HashMap::new(),
            fill,
        })
    }
    /// Whether the references before that of `record` are written when it is processed.
    pub(super) fn completes(&self, record: &SAMRecord) -> bool {
        record.getReferenceIndex().is_ok_and(|r| r > self.current)
    }
    /// Replace the stored file pointers. The new ones must have the same order.
    pub(super) fn relocate(&mut self, locate: impl Fn(i64) -> i64) {
        self.stats.relocate(&locate);
        if let Some(builder) = &mut self.builder {
            builder.relocate(&locate);
        }
    }
    // Equivalence: EQH-INDEX-PROJECTION
    /// `processAlignment` for the rows of `FactorySamReader::index_records`, in their order. The
    /// indexer needs the header of that reader.
    pub fn processInput(&mut self, row: &BAMIndexInput) -> Result<(), SAMException> {
        let (reference, start, end, chunk) = match &row.0 {
            IndexInput::Full(record) => return self.processAlignment(record),
            IndexInput::Mapped {
                reference,
                start,
                end,
                chunk,
            } => (*reference, *start, *end, *chunk),
        };
        // The reader gives the first record of a reference in full, but a caller can skip it.
        if reference != self.current {
            self.advanceToReference(reference)?;
        }
        if reference != self.current {
            return Err(SAMException::withMessage(format!(
                "Unexpected reference {reference} when constructing index for {}",
                self.current
            )));
        }
        let length = *self.lengths.get(reference as usize).ok_or_else(|| {
            SAMException::withMessage(format!(
                "Reference {reference} is outside the sequence dictionary"
            ))
        })?;
        self.stats.record_chunk_flags(false, chunk);
        self.addAlignment(reference, length, start, end, chunk, None)
    }
    pub fn processAlignment(&mut self, record: &SAMRecord) -> Result<(), SAMException> {
        self.process_with_chunk(record, None)
    }
    // A writer that owns the record already has its exact virtual offsets.
    // Public processAlignment still observes and updates shared spans.
    pub(super) fn process_with_chunk(
        &mut self,
        record: &SAMRecord,
        direct: Option<Chunk>,
    ) -> Result<(), SAMException> {
        self.process(record, direct)
            .map_err(|e| match record.toString() {
                Ok(text) => SAMException::withMessageAndCause(
                    format!("Exception creating BAM index for record {text}"),
                    e,
                ),
                // The exception of the message takes the place of the first one.
                Err(e) => record_failure(e),
            })
    }
    fn process(&mut self, record: &SAMRecord, direct: Option<Chunk>) -> Result<(), SAMException> {
        let reference = record.getReferenceIndex().map_err(record_failure)?;
        if reference != SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX && reference != self.current {
            self.advanceToReference(reference)?;
        }
        let start = record.getAlignmentStart();
        match direct {
            Some(chunk) if start != SAMRecord::NO_ALIGNMENT_START => {
                self.stats.record_chunk(record, chunk)
            }
            _ => self.stats.recordMetaData(record)?,
        }
        if start == SAMRecord::NO_ALIGNMENT_START {
            return Ok(());
        }
        if reference != self.current {
            return Err(SAMException::withMessage(format!(
                "Unexpected reference {reference} when constructing index for {} for record {}",
                self.current,
                record.toString().unwrap_or_default()
            )));
        }
        let length = *self.lengths.get(reference as usize).ok_or_else(|| {
            SAMException::withMessage(format!(
                "Reference {reference} is outside the sequence dictionary"
            ))
        })?;
        let (shared, chunk) = if let Some(chunk) = direct {
            (None, chunk)
        } else {
            let source = record
                .getFileSource()
                .ok_or_else(|| SAMException::withMessage("Missing BAM file source"))?;
            let shared = source.getSpan::<SharedBAMFileSpan>();
            let chunk = SharedBAMFileSpan::sourceChunk(source)
                .ok_or_else(|| {
                    SAMException::withMessage(format!(
                        "No source (virtual file offsets); needed for indexing on BAM Record {}",
                        record.toString().unwrap_or_default()
                    ))
                })?
                .map_err(SAMException::withMessage)?;
            (shared, chunk)
        };
        let end = record.getAlignmentEnd().map_err(record_failure)?;
        self.addAlignment(reference, length, start, end, chunk, shared)
    }
    fn addAlignment(
        &mut self,
        reference: i32,
        length: i32,
        start: i32,
        end: i32,
        chunk: Chunk,
        shared: Option<&SharedBAMFileSpan>,
    ) -> Result<(), SAMException> {
        let feature = Alignment {
            start,
            end,
            bin: SAMRecord::alignmentBin(start, end).map_err(record_failure)?,
            chunk,
        };
        let builder = self
            .builder
            .get_or_insert_with(|| BinningIndexBuilder::withOptions(reference, length, self.fill));
        let number = feature.bin;
        // The common value path needs no alias bookkeeping.
        if shared.is_none() && !self.aliases.contains_key(&number) {
            return builder.processFeature(&feature).map_err(index_failure);
        }
        // Other builders can have extended our tail since the last call.
        // Refresh it before testing adjacency, and propagate a coalescence
        // back to the *old* handle, not the current record's handle.
        let before = builder
            .bin_mut(number)
            .map_or(0, |bin| bin.getChunkList().len());
        let previous = self
            .aliases
            .get(&number)
            .and_then(|v| v.last())
            .filter(|(slot, _)| slot + 1 == before)
            .map(|(_, handle)| handle);
        if let Some(handle) = previous {
            if let Some(tail) = builder
                .bin_mut(number)
                .and_then(|bin| bin.getLastChunkMut())
            {
                *tail = handle.getSingleChunk().map_err(SAMException::withMessage)?;
            }
        }
        let result = builder.processFeature(&feature);
        if let Some(bin) = builder.bin_mut(number) {
            if bin.getChunkList().len() > before {
                if let Some(handle) = shared {
                    self.aliases
                        .entry(number)
                        .or_default()
                        .push((before, handle.clone()));
                }
            } else if let (Some(handle), Some(tail)) = (previous, bin.getLastChunk()) {
                handle.extendTo(tail.getChunkEnd());
            }
        }
        result.map_err(index_failure)
    }
    fn refreshSharedChunks(&mut self) -> Result<(), SAMException> {
        let Some(builder) = &mut self.builder else {
            return Ok(());
        };
        // A handle may still be retained in another indexer's active bin
        // after it has ceased to be our own tail.
        for (&number, handles) in &self.aliases {
            if let Some(bin) = builder.bin_mut(number) {
                for (slot, handle) in handles {
                    if let Some(item) = bin.getChunkListMut().get_mut(*slot) {
                        *item = handle.getSingleChunk().map_err(SAMException::withMessage)?;
                    }
                }
            }
        }
        Ok(())
    }
    fn advanceToReference(&mut self, next: i32) -> Result<(), SAMException> {
        if next > self.lengths.len() as i32 {
            return Err(SAMException::withMessage(format!(
                "Reference {next} is outside the sequence dictionary"
            )));
        }
        while self.current < next {
            self.refreshSharedChunks()?;
            let content = self
                .builder
                .as_mut()
                .and_then(BinningIndexBuilder::generateIndexContent)
                .map(|bins| BAMIndexContent::fromIndex(bins, self.stats));
            self.output.writeReference(content.as_ref())?;
            self.builder = None;
            self.aliases.clear();
            self.current += 1;
            self.stats.newReference();
        }
        Ok(())
    }
    pub fn finish(&mut self) -> Result<(), SAMException> {
        self.advanceToReference(self.lengths.len() as i32)?;
        self.output
            .writeNoCoordinateRecordCount(self.stats.getNoCoordinateRecordCount())?;
        self.output.close()
    }
    /// Iterator form of the SamReader overload. Each placed record must
    /// carry its original span, including exclusive end position.
    pub fn createIndex<R: Borrow<SAMRecord>>(
        records: impl IntoIterator<Item = R>,
        header: &SAMFileHeader,
        output: impl AsRef<Path>,
    ) -> Result<(), SAMException> {
        Self::createIndexWithLog(records, header, output, None)
    }

    /// Emit the optional progress line before indexing every millionth record.
    pub fn createIndexWithLog<R: Borrow<SAMRecord>>(
        records: impl IntoIterator<Item = R>,
        header: &SAMFileHeader,
        output: impl AsRef<Path>,
        log: Option<&super::util::Log>,
    ) -> Result<(), SAMException> {
        let writer = Self::fromFile(output, header)?;
        writer.index_records(records.into_iter().map(Ok), log)
    }

    /// Consume a stream once, preserving the first record or index error.
    pub(super) fn index_records<R: Borrow<SAMRecord>, E: From<SAMException>>(
        mut self,
        records: impl Iterator<Item = Result<R, E>>,
        log: Option<&super::util::Log>,
    ) -> Result<(), E> {
        for (index, record) in records.enumerate() {
            let record = record?;
            let count = index + 1;
            if count.is_multiple_of(1_000_000) {
                if let Some(log) = log {
                    log.info([format!("{count} reads processed ...")]);
                }
            }
            self.processAlignment(record.borrow())?;
        }
        self.finish().map_err(E::from)
    }
}
