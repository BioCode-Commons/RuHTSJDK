//! External CRAM block adapter for the adaptive arithmetic codec.
//! The stored flags control encoding. Decoding uses each block's own flags.
#![allow(non_snake_case)]
use super::super::ExternalCompressor;
use super::{RangeDecode, RangeEncode, RangeParams};
use crate::htsjdk::samtools::cram::structure::{
    block::BlockCompressionMethod as Method, CRAMCodecModelContext,
};
use std::{borrow::Cow, fmt, io};

#[derive(Clone, Copy, Debug, Default)]
pub struct RangeExternalCompressor {
    flags: i32,
    encoder: RangeEncode,
    decoder: RangeDecode,
}
impl RangeExternalCompressor {
    pub const fn new(encoder: RangeEncode, decoder: RangeDecode) -> Self {
        Self::withFlags(0, encoder, decoder)
    }
    pub const fn withFlags(flags: i32, encoder: RangeEncode, decoder: RangeDecode) -> Self {
        Self {
            flags,
            encoder,
            decoder,
        }
    }
}
impl ExternalCompressor for RangeExternalCompressor {
    fn compress<'a>(
        &self,
        data: &'a [u8],
        _context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<Cow<'a, [u8]>> {
        self.encoder
            .compress(data, RangeParams::new(self.flags))
            .map(Cow::Owned)
    }
    fn uncompress<'a>(&self, data: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
        self.decoder.uncompress(data).map(Cow::Owned)
    }
    fn getMethod(&self) -> io::Result<Method> {
        Ok(Method::ADAPTIVE_ARITHMETIC)
    }
    fn codec(&self) -> Option<(Method, i32)> {
        Some((Method::ADAPTIVE_ARITHMETIC, self.flags))
    }
}
impl fmt::Display for RangeExternalCompressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({})", Method::ADAPTIVE_ARITHMETIC, self.flags)
    }
}
