//! Binary feature codecs share the same positional buffer for sequential
//! and indexed access. A decoder controls the exact number of bytes consumed.
#![allow(non_snake_case)]

use super::{
    index::tabix::TabixFormat, readers::PositionalBufferedStream, CodecSource, FeatureCodec,
    FeatureCodecHeader, TribbleException,
};
use crate::htsjdk::samtools::util::RuntimeIOException;
use std::io::{self, Read};

pub trait BinaryFeatureCodec: FeatureCodec {
    fn decodeBinary<R: Read>(
        &mut self,
        source: &mut PositionalBufferedStream<R>,
    ) -> io::Result<Option<Self::Record>>;
    fn decodeBinaryLoc<R: Read>(
        &mut self,
        source: &mut PositionalBufferedStream<R>,
    ) -> io::Result<Option<Self::Record>> {
        self.decodeBinary(source)
    }
    fn readBinaryHeader<R: Read>(
        &mut self,
        source: &mut PositionalBufferedStream<R>,
    ) -> io::Result<FeatureCodecHeader<Self::Header>>;

    /// The already-buffered branch of both Java source factories.
    fn makeSourceFromPositional<R: Read>(
        &self,
        source: PositionalBufferedStream<R>,
    ) -> PositionalBufferedStream<R> {
        source
    }
}

impl<C: BinaryFeatureCodec, R: Read> CodecSource<C> for PositionalBufferedStream<R> {
    type Input = R;
    fn fromStream(input: R) -> io::Result<Self> {
        Ok(Self::new(input))
    }
    fn decodeRecord(&mut self, codec: &mut C) -> io::Result<Option<C::Record>> {
        codec.decodeBinary(self)
    }
    fn decodeLocation(&mut self, codec: &mut C) -> io::Result<Option<C::Record>> {
        codec.decodeBinaryLoc(self)
    }
    fn readSourceHeader(&mut self, codec: &mut C) -> io::Result<FeatureCodecHeader<C::Header>> {
        codec.readBinaryHeader(self)
    }
    fn sourceDone(&mut self) -> io::Result<bool> {
        self.isDone().map_err(|err| {
            io::Error::new(
                err.kind(),
                RuntimeIOException::withMessageAndCause("Failure reading from stream.", err),
            )
        })
    }
    fn closeSource(&mut self) {
        self.close();
    }
    fn defaultTabixFormat() -> Result<TabixFormat, TribbleException> {
        Err(TribbleException::new(
            "Binary codecs does not support tabix",
        ))
    }
}
