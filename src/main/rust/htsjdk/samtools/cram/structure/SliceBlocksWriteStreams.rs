//! Core bit output and content-ID-indexed external byte writers for a slice.
#![allow(non_snake_case)]
use super::{block::Block, CRAMCodecModelContext, CompressionHeader, SliceBlocks};
use crate::htsjdk::samtools::cram::{
    encoding::FactoryWriteStreams,
    io::{CRAMByteWriter, DefaultBitOutputStream},
    CRAMException,
};
use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
};

/// The data of the external blocks without compression, by content ID.
pub(crate) type RawStreams = Vec<(i32, Vec<u8>)>;

pub struct SliceBlocksWriteStreams<'a> {
    header: &'a CompressionHeader,
    core: DefaultBitOutputStream<Vec<u8>>,
    external: BTreeMap<i32, CRAMByteWriter>,
}
impl<'a> SliceBlocksWriteStreams<'a> {
    pub fn new(header: &'a CompressionHeader) -> Self {
        let external = header
            .getEncodingMap()
            .getExternalIDs()
            .into_iter()
            .map(|id| (id, CRAMByteWriter::new()))
            .collect();
        Self {
            header,
            core: DefaultBitOutputStream::new(Vec::new()),
            external,
        }
    }
    pub fn getCoreOutputStream(&mut self) -> &mut DefaultBitOutputStream<Vec<u8>> {
        &mut self.core
    }
    pub fn getExternalWriter(&mut self, id: i32) -> Option<&mut CRAMByteWriter> {
        self.external.get_mut(&id)
    }
    /// Multiple codecs can share these handles and advance the same writer.
    pub fn factoryWriteStreams(&mut self) -> FactoryWriteStreams<'_> {
        let mut streams = FactoryWriteStreams::new().withCore(&mut self.core);
        for (&id, writer) in &mut self.external {
            streams = streams.withExternal(id, writer);
        }
        streams
    }
    /// Flush the partial core byte and give away the core block and the external buffers, in the
    /// order of their content IDs.
    pub(crate) fn into_streams(mut self) -> io::Result<(Block, RawStreams)> {
        self.core.close()?;
        let core = Block::createRawCoreDataBlock(std::mem::take(self.core.getMut()))?;
        let external = self.external.into_iter();
        Ok((core, external.map(|(id, w)| (id, w.into_bytes())).collect()))
    }
    /// Flush the partial core byte, then compress all external buffers in
    /// signed content-ID order. Flushing leaves the accumulated data intact.
    pub fn flushStreamsToBlocks(
        &mut self,
        context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<SliceBlocks> {
        self.core.close()?;
        let core = Block::createRawCoreDataBlock(self.core.getRef().clone())?;
        let mut blocks = Vec::with_capacity(self.external.len());
        for (&id, writer) in &self.external {
            if id == Block::NO_CONTENT_ID {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    CRAMException::withMessage(format!(
                        "A valid content ID is required.  Given: {id}"
                    )),
                ));
            }
            blocks.push(
                self.header
                    .getEncodingMap()
                    .createCompressedBlockForWriter(context, id, writer)?,
            );
        }
        SliceBlocks::new(core, blocks)
    }
}
