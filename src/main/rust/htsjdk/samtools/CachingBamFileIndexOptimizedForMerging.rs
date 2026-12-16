//! Last-reference BAI cache for headerless BAM parts. Empty references are
//! cached as absent, so a merge never allocates a contig-sized slot array for
//! every empty partition.
#![allow(non_snake_case)]
use super::{
    seekablestream::SeekableStream, AbstractBAMFileIndex as Base, BAMFileSpan, BAMIndex,
    BAMIndexContent, BAMIndexError as Error, BAMIndexMetaData, Bin, BinList, BrowseableBAMIndex,
    Chunk, GenomicIndexUtil as Genomic, SAMSequenceDictionary,
};
use std::{
    ops::{Deref, DerefMut},
    rc::Rc,
};

type Result<T> = std::result::Result<T, Error>;

pub struct CachingBamFileIndexOptimizedForMerging<'a> {
    index: Base<'a>,
    reference: Option<i32>,
    last: Option<Rc<BAMIndexContent>>,
    hits: i64,
    misses: i64,
}
impl<'a> Deref for CachingBamFileIndexOptimizedForMerging<'a> {
    type Target = Base<'a>;
    fn deref(&self) -> &Self::Target {
        &self.index
    }
}
impl DerefMut for CachingBamFileIndexOptimizedForMerging<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.index
    }
}
impl<'a> CachingBamFileIndexOptimizedForMerging<'a> {
    pub fn new(
        stream: impl SeekableStream + 'a,
        dictionary: Option<&SAMSequenceDictionary>,
    ) -> Result<Self> {
        Ok(Self {
            index: Base::fromSeekable(stream, dictionary)?,
            reference: None,
            last: None,
            hits: 0,
            misses: 0,
        })
    }
    pub fn query(
        &mut self,
        reference: i32,
        start: i32,
        end: i32,
    ) -> Result<Option<BAMIndexContent>> {
        if reference >= self.index.getNumberOfReferences()? {
            return Ok(None);
        }
        self.index.skipToSequence(reference)?;
        if self.index.readInteger()? == 0 {
            return Ok(None);
        }
        self.index.query(reference, start, end)
    }
    pub fn getQueryResults(&mut self, reference: i32) -> Result<Option<Rc<BAMIndexContent>>> {
        if self.reference == Some(reference) {
            self.hits = self.hits.wrapping_add(1);
        } else {
            self.last = self.query(reference, 1, -1)?.map(Rc::new);
            self.reference = Some(reference);
            self.misses = self.misses.wrapping_add(1);
        }
        Ok(self.last.clone())
    }
    pub fn getCacheHits(&self) -> i64 {
        self.hits
    }
    pub fn getCacheMisses(&self) -> i64 {
        self.misses
    }
    pub fn getSpanOverlapping(
        &mut self,
        reference: i32,
        start: i32,
        end: i32,
    ) -> Result<Option<BAMFileSpan>> {
        let Some(index) = self.getQueryResults(reference)? else {
            return Ok(None);
        };
        Ok(index
            .getChunksOverlapping(start, end)
            .map_err(Error::Index)?
            .map(BAMFileSpan::fromChunks))
    }
    pub fn getBinsOverlapping(&self, reference: i32, start: i32, end: i32) -> Option<BinList> {
        Genomic::regionToBins(start, end).map(|bins| BinList::new(reference, bins))
    }
    pub fn getSpanOverlappingBin(&mut self, bin: Option<&Bin>) -> Result<Option<BAMFileSpan>> {
        let Some(bin) = bin else {
            return Ok(None);
        };
        let Some(index) = self.getQueryResults(bin.getReferenceSequence())? else {
            return Ok(None);
        };
        let level = Base::binLevel(bin)?;
        let first = Base::binBounds(bin)?.0;
        let mut chunks = Vec::new();
        let mut add = |number| -> Result<()> {
            if let Some(current) = index.getBins().getBin(number).map_err(Error::Index)? {
                chunks.extend_from_slice(current.getChunkList());
            }
            Ok(())
        };
        add(bin.getBinNumber())?;
        for ancestor in (0..level).rev() {
            let width = Genomic::BIN_GENOMIC_SPAN / Base::levelSize(ancestor)?;
            add(Base::getFirstBinInLevel(ancestor)? + first / width)?;
        }
        let minimum = index
            .getLinearIndex()
            .getMinimumOffset(first)
            .map_err(Error::Index)?;
        Ok(Some(BAMFileSpan::fromChunks(Chunk::optimizeChunkList(
            &mut chunks,
            minimum,
        ))))
    }
}
impl BAMIndex for CachingBamFileIndexOptimizedForMerging<'_> {
    fn getSpanOverlapping(
        &mut self,
        reference: i32,
        start: i32,
        end: i32,
    ) -> Result<Option<BAMFileSpan>> {
        Self::getSpanOverlapping(self, reference, start, end)
    }
    fn getStartOfLastLinearBin(&mut self) -> Result<i64> {
        self.index.getStartOfLastLinearBin()
    }
    fn getMetaData(&mut self, reference: i32) -> Result<Option<BAMIndexMetaData>> {
        self.index.getMetaData(reference)
    }
    fn close(&mut self) -> Result<()> {
        self.index.close()
    }
}
impl BrowseableBAMIndex for CachingBamFileIndexOptimizedForMerging<'_> {
    fn getLevelSize(&self, level: i32) -> Result<i32> {
        self.index.getLevelSize(level)
    }
    fn getLevelForBin(&self, bin: &Bin) -> Result<i32> {
        self.index.getLevelForBin(bin)
    }
    fn getFirstLocusInBin(&self, bin: &Bin) -> Result<i32> {
        self.index.getFirstLocusInBin(bin)
    }
    fn getLastLocusInBin(&self, bin: &Bin) -> Result<i32> {
        self.index.getLastLocusInBin(bin)
    }
    fn getBinsOverlapping(&self, reference: i32, start: i32, end: i32) -> Option<BinList> {
        Self::getBinsOverlapping(self, reference, start, end)
    }
    fn getSpanOverlappingBin(&mut self, bin: Option<&Bin>) -> Result<Option<BAMFileSpan>> {
        Self::getSpanOverlappingBin(self, bin)
    }
}
