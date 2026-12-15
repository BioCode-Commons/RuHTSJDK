//! Access to the BAI bin tree and spans covering an individual bin.
#![allow(non_snake_case)]
use super::{BAMFileSpan, BAMIndex, BAMIndexError, Bin, BinList};

pub trait BrowseableBAMIndex: BAMIndex {
    fn getLevelSize(&self, levelNumber: i32) -> Result<i32, BAMIndexError>;
    fn getLevelForBin(&self, bin: &Bin) -> Result<i32, BAMIndexError>;
    fn getFirstLocusInBin(&self, bin: &Bin) -> Result<i32, BAMIndexError>;
    fn getLastLocusInBin(&self, bin: &Bin) -> Result<i32, BAMIndexError>;
    fn getBinsOverlapping(
        &self,
        referenceIndex: i32,
        startPos: i32,
        endPos: i32,
    ) -> Option<BinList>;
    fn getSpanOverlappingBin(
        &mut self,
        bin: Option<&Bin>,
    ) -> Result<Option<BAMFileSpan>, BAMIndexError>;
}
