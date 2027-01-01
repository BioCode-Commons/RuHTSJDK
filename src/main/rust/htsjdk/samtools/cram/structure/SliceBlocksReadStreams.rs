//! Decoded input streams for a CRAM slice. Each stream owns its bytes,
//! including a snapshot of any RAW block. Factory handles borrow the
//! current cursors and can be shared by multiple data series.
#![allow(non_snake_case)]
use super::{CompressorCache, SliceBlocks};
use crate::htsjdk::samtools::cram::{
    encoding::FactoryReadStreams,
    io::{CRAMByteReader, DefaultBitInputStream},
};
use std::{collections::BTreeMap, io};

pub struct SliceBlocksReadStreams {
    core: DefaultBitInputStream<CRAMByteReader>,
    external: BTreeMap<i32, CRAMByteReader>,
}
impl SliceBlocksReadStreams {
    pub fn new(blocks: &SliceBlocks, cache: &mut CompressorCache) -> io::Result<Self> {
        if blocks.getNumberOfExternalBlocks() == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "sliceBlocks must have been initialized",
            ));
        }
        let bytes = blocks
            .getCoreBlock()
            .getUncompressedContent(cache)?
            .into_owned();
        let core = DefaultBitInputStream::new(CRAMByteReader::new(bytes));
        let mut external = BTreeMap::new();
        for id in blocks.getExternalContentIDs() {
            if let Some(block) = blocks.getExternalBlock(id) {
                let bytes = block.getUncompressedContent(cache)?.into_owned();
                external.insert(id, CRAMByteReader::new(bytes));
            }
        }
        Ok(Self { core, external })
    }
    pub fn getCoreBlockInputStream(&mut self) -> &mut DefaultBitInputStream<CRAMByteReader> {
        &mut self.core
    }
    pub fn getExternalReader(&mut self, id: i32) -> Option<&mut CRAMByteReader> {
        self.external.get_mut(&id)
    }
    /// Clone the returned handle set when constructing multiple readers
    /// for interleaved series. No payload or cursor state is copied.
    pub(crate) fn factoryReadStreams(&mut self) -> FactoryReadStreams<'_> {
        let mut streams = FactoryReadStreams::new().withCore(&mut self.core);
        for (&id, reader) in &mut self.external {
            streams = streams.withExternal(id, reader);
        }
        streams
    }
}
