//! CRAM quality-block adapter. Zero-length records and their flags are
//! removed together before the FQZComp encoder consumes the data.
#![allow(non_snake_case)]
use super::super::ExternalCompressor;
use super::{FQZCompDecode, FQZCompEncode, FQZUtils};
use crate::htsjdk::samtools::cram::structure::{
    block::BlockCompressionMethod as Method, CRAMCodecModelContext,
};
use std::{borrow::Cow, cell::RefCell, fmt, io};

#[derive(Default)]
pub struct FQZCompExternalCompressor {
    encoder: RefCell<FQZCompEncode>,
}
impl FQZCompExternalCompressor {
    /// The decoder has no mutable instance state.
    pub fn new(encoder: FQZCompEncode, _decoder: FQZCompDecode) -> Self {
        Self {
            encoder: RefCell::new(encoder),
        }
    }
}

impl ExternalCompressor for FQZCompExternalCompressor {
    fn compress<'a>(
        &self,
        data: &'a [u8],
        context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<Cow<'a, [u8]>> {
        if data.is_empty() {
            return Ok(Cow::Borrowed(data));
        }
        let single = [i32::try_from(data.len()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Input exceeds Java array length",
            )
        })?];
        let lengths = context
            .and_then(CRAMCodecModelContext::getQualityScoreLengths)
            .filter(|values| values.iter().copied().fold(0, i32::wrapping_add) == single[0])
            .unwrap_or(&single);
        let flags = context.and_then(CRAMCodecModelContext::getBamFlags);
        let mut encoder = self
            .encoder
            .try_borrow_mut()
            .map_err(|e| io::Error::new(io::ErrorKind::WouldBlock, e))?;
        if !lengths.contains(&0) {
            return encoder
                .compressWithFlags(data, lengths, flags)
                .map(Cow::Owned);
        }
        let mut filtered = Vec::with_capacity(lengths.len());
        let mut kept_flags = flags.map(|_| Vec::with_capacity(lengths.len()));
        for (i, &length) in lengths.iter().enumerate() {
            if length != 0 {
                filtered.push(length);
                if let (Some(source), Some(kept)) = (flags, &mut kept_flags) {
                    kept.push(
                        *source
                            .get(i)
                            .ok_or_else(|| FQZUtils::bounds(i as i32, source.len()))?,
                    );
                }
            }
        }
        encoder
            .compressWithFlags(data, &filtered, kept_flags.as_deref())
            .map(Cow::Owned)
    }
    fn uncompress<'a>(&self, data: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
        if data.is_empty() {
            return Ok(Cow::Borrowed(data));
        }
        FQZCompDecode::uncompress(data).map(Cow::Owned)
    }
    fn getMethod(&self) -> io::Result<Method> {
        Ok(Method::FQZCOMP)
    }
    fn codec(&self) -> Option<(Method, i32)> {
        Some((
            Method::FQZCOMP,
            <dyn ExternalCompressor>::NO_COMPRESSION_ARG,
        ))
    }
}
impl fmt::Display for FQZCompExternalCompressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Method::FQZCOMP, f)
    }
}
