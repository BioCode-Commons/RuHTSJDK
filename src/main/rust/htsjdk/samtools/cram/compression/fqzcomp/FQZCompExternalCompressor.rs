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

    // The single fallback lives on the caller's stack. Preserve the Java
    // signed int sum when deciding whether the supplied boundaries apply.
    fn getRecordLengths<'a>(
        single: &'a [i32; 1],
        context: Option<&'a CRAMCodecModelContext>,
    ) -> &'a [i32] {
        context
            .and_then(CRAMCodecModelContext::getQualityScoreLengths)
            .filter(|lengths| lengths.iter().copied().fold(0, i32::wrapping_add) == single[0])
            .unwrap_or(single)
    }

    fn filterNonZero(values: &[i32]) -> Cow<'_, [i32]> {
        if !values.contains(&0) {
            return Cow::Borrowed(values);
        }
        let count = values.iter().filter(|&&n| n != 0).count();
        let mut result = Vec::with_capacity(count);
        result.extend(values.iter().copied().filter(|&n| n != 0));
        Cow::Owned(result)
    }

    // Reuse the number of surviving lengths instead of rescanning the
    // filter. The fallback case intentionally retains the original flags.
    fn filterByNonZero<'a>(
        values: &'a [i32],
        filter: &[i32],
        count: usize,
    ) -> io::Result<Cow<'a, [i32]>> {
        if count == filter.len() {
            return Ok(Cow::Borrowed(values));
        }
        let mut result = Vec::with_capacity(count);
        for (i, &length) in filter.iter().enumerate() {
            if length != 0 {
                result.push(
                    *values
                        .get(i)
                        .ok_or_else(|| FQZUtils::bounds(i as i32, values.len()))?,
                );
            }
        }
        Ok(Cow::Owned(result))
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
        let all_lengths = Self::getRecordLengths(&single, context);
        let all_flags = context.and_then(CRAMCodecModelContext::getBamFlags);
        let lengths = Self::filterNonZero(all_lengths);
        let flags = all_flags
            .map(|values| Self::filterByNonZero(values, all_lengths, lengths.len()))
            .transpose()?;
        self.encoder
            .try_borrow_mut()
            .map_err(|e| io::Error::new(io::ErrorKind::WouldBlock, e))?
            .compressWithFlags(data, &lengths, flags.as_deref())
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
}
impl fmt::Display for FQZCompExternalCompressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Method::FQZCOMP, f)
    }
}
