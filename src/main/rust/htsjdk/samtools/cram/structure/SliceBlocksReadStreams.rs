//! Decoded input streams for a CRAM slice. Each stream owns its bytes,
//! including a snapshot of any RAW block. Factory handles borrow the
//! current cursors and can be shared by multiple data series.
#![allow(non_snake_case)]
use super::{block::Block, CompressorCache, SliceBlocks};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{
    cram::{
        encoding::FactoryReadStreams,
        io::{CRAMByteReader, CramInput, DefaultBitInputStream},
    },
    util::heap_limit,
};
use std::{collections::BTreeMap, io};

pub struct SliceBlocksReadStreams {
    core: DefaultBitInputStream<CRAMByteReader>,
    external: BTreeMap<i32, CRAMByteReader>,
    /// All blocks of a slice are in memory together. A small file can declare a lot of them.
    pub(crate) reserved: heap_limit::Reserved,
}
impl SliceBlocksReadStreams {
    pub fn new(blocks: &SliceBlocks, cache: &mut CompressorCache) -> io::Result<Self> {
        if blocks.getNumberOfExternalBlocks() == 0 {
            return Err(thrown::argument(
                io::ErrorKind::InvalidInput,
                "sliceBlocks must have been initialized",
            ));
        }
        let mut reserved = heap_limit::Reserved::default();
        let mut content = |block: &Block| {
            heap_limit::make_room(block.getUncompressedContentSize().max(0) as usize);
            let bytes = block.getUncompressedContent(cache)?;
            reserved.add(bytes.len())?;
            Ok::<_, io::Error>(bytes.into_owned())
        };
        let mut streams = Self::from_blocks(blocks, &mut content)?;
        streams.reserved = reserved;
        Ok(streams)
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn from_blocks(
        blocks: &SliceBlocks,
        mut content: impl FnMut(&Block) -> io::Result<Vec<u8>>,
    ) -> io::Result<Self> {
        let bytes = content(blocks.getCoreBlock())?;
        let core = DefaultBitInputStream::new(CRAMByteReader::new(bytes));
        let mut external = BTreeMap::new();
        for id in blocks.getExternalContentIDs() {
            if let Some(block) = blocks.getExternalBlock(id) {
                external.insert(id, CRAMByteReader::new(content(block)?));
            }
        }
        Ok(Self {
            core,
            external,
            reserved: heap_limit::Reserved::default(),
        })
    }
    // Equivalence: EQH-CRAM-AHEAD
    /// Restart just the series, keeping the decoder cache and heap reservation.
    pub(crate) fn rewind(&mut self) -> io::Result<()> {
        self.core.rewind()?;
        for reader in self.external.values_mut() {
            reader.reset_input()?;
        }
        Ok(())
    }

    pub fn getCoreBlockInputStream(&mut self) -> &mut DefaultBitInputStream<CRAMByteReader> {
        &mut self.core
    }
    pub fn getExternalReader(&mut self, id: i32) -> Option<&mut CRAMByteReader> {
        self.external.get_mut(&id)
    }
    /// Clone the returned handle set when constructing multiple readers
    /// for interleaved series. No payload or cursor state is copied.
    pub fn factoryReadStreams(&mut self) -> FactoryReadStreams<'_> {
        let mut streams = FactoryReadStreams::new().withCore(&mut self.core);
        for (&id, reader) in &mut self.external {
            streams = streams.withExternal(id, reader);
        }
        streams
    }
}
