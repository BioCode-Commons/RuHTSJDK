//! CRAM block codec interface. Shared handles retain the state of a
//! compressor or cache within one thread. RAW borrows the input bytes.
#![allow(non_snake_case)]
use super::super::structure::{block::BlockCompressionMethod as Method, CRAMCodecModelContext};
use super::{
    GZIPExternalCompressor, RANS4x8ExternalCompressor, RANSNx16ExternalCompressor,
    RAWExternalCompressor,
};
use crate::htsjdk::samtools::cram::thrown;
use std::{
    any::Any,
    borrow::Cow,
    fmt::Display,
    io::{self, ErrorKind},
    rc::Rc,
};

/// What a job computes for one block, instead of the compressor itself.
pub struct CompressionPlan {
    /// The index of the first codec among the candidates of the compressor.
    pub(crate) first: usize,
    /// The arguments of `getCompressorForMethod`.
    pub(crate) codecs: Vec<(Method, i32)>,
}

pub trait ExternalCompressor: Any + Display {
    fn compress<'a>(
        &self,
        data: &'a [u8],
        context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<Cow<'a, [u8]>>;
    fn uncompress<'a>(&self, data: &'a [u8]) -> io::Result<Cow<'a, [u8]>>;
    fn getMethod(&self) -> io::Result<Method>;
    fn toString(&self) -> String {
        self.to_string()
    }

    /// The arguments of `getCompressorForMethod` for a codec that gives the same bytes. There are
    /// none if they depend on more than the data and the context.
    #[doc(hidden)]
    fn codec(&self) -> Option<(Method, i32)> {
        None
    }
    // Equivalence: EQH-CRAM-POOL
    /// The codecs whose results `settle` can need for a block, if up to `ahead` other blocks are
    /// settled before it.
    #[doc(hidden)]
    fn plan(&self, _ahead: i32) -> Option<CompressionPlan> {
        self.codec().map(|codec| CompressionPlan {
            first: 0,
            codecs: vec![codec],
        })
    }
    // Equivalence: EQH-CRAM-POOL
    /// Do what `compress` and `getMethod` do for data that is not empty. `results` are the bytes
    /// that the codecs of the plan made of it.
    #[doc(hidden)]
    fn settle(
        &self,
        _plan: &CompressionPlan,
        mut results: Vec<Vec<u8>>,
    ) -> io::Result<(Method, Vec<u8>)> {
        Ok((self.getMethod()?, results.swap_remove(0)))
    }

    #[doc(hidden)]
    fn comparison_arg(&self) -> Option<i32> {
        None
    }
    fn equals(&self, other: Option<&dyn ExternalCompressor>) -> bool {
        other.is_some_and(|rhs| {
            self.type_id() == rhs.type_id()
                && self.getMethod().ok() == rhs.getMethod().ok()
                && self.comparison_arg() == rhs.comparison_arg()
        })
    }
    /// Use the local enum hashes in place of JVM-specific identity hashes.
    fn hashCode(&self) -> i32 {
        self.getMethod().map_or(0, |method| method.hashCode())
    }
}

impl dyn ExternalCompressor {
    pub const NO_COMPRESSION_ARG: i32 = -1;

    /// Select one of the nine native CRAM block codecs.
    pub fn getCompressorForMethod(
        method: Method,
        arg: i32,
    ) -> io::Result<Rc<dyn ExternalCompressor>> {
        if matches!(method, Method::RAW | Method::LZMA | Method::BZIP2)
            && arg != Self::NO_COMPRESSION_ARG
        {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("Invalid compression arg ({arg}) requested for CRAM {method} compressor"),
            ));
        }
        let use_default = arg == Self::NO_COMPRESSION_ARG;
        Ok(match method {
            Method::RAW => Rc::new(RAWExternalCompressor::new()),
            Method::GZIP => Rc::new(if use_default {
                GZIPExternalCompressor::new()
            } else {
                GZIPExternalCompressor::withCompressionLevel(arg)?
            }),
            Method::RANS => Rc::new(RANS4x8ExternalCompressor::withOrderInt(
                if use_default { 0 } else { arg },
                Default::default(),
                Default::default(),
            )?),
            Method::NAME_TOKENISER => {
                Rc::new(super::nametokenisation::NameTokeniserExternalCompressor::default())
            }
            Method::FQZCOMP => Rc::new(super::fqzcomp::FQZCompExternalCompressor::default()),
            Method::ADAPTIVE_ARITHMETIC => {
                Rc::new(super::range::RangeExternalCompressor::withFlags(
                    if use_default { 0 } else { arg },
                    Default::default(),
                    Default::default(),
                ))
            }
            Method::RANSNx16 => Rc::new(RANSNx16ExternalCompressor::withFlags(
                if use_default { 0 } else { arg },
                Default::default(),
                Default::default(),
            )),
            Method::BZIP2 => Rc::new(super::BZIP2ExternalCompressor::new()),
            Method::LZMA => Rc::new(super::LZMAExternalCompressor::new()),
        })
    }
}
