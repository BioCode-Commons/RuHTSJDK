//! CRAM block codec interface. Shared handles retain the state of a
//! compressor or cache within one thread. RAW borrows the input bytes.
#![allow(non_snake_case)]
use super::super::structure::{block::BlockCompressionMethod as Method, CRAMCodecModelContext};
use super::{
    GZIPExternalCompressor, RANS4x8ExternalCompressor, RANSNx16ExternalCompressor,
    RAWExternalCompressor,
};
use std::{
    any::Any,
    borrow::Cow,
    cell::Cell,
    fmt::Display,
    io::{self, ErrorKind},
    rc::Rc,
};

// Mirrors the base-class method state for a compressor that determines
// its method at runtime. A fixed codec returns its constant method directly.
pub(super) struct MethodState(Cell<Option<Method>>);

impl MethodState {
    pub(super) const fn new(method: Option<Method>) -> Self {
        Self(Cell::new(method))
    }

    pub(super) fn setMethod(&self, method: Option<Method>) {
        self.0.set(method);
    }

    pub(super) fn getMethod(&self) -> io::Result<Method> {
        self.0.get().ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidInput,
                "Compression method has not been determined yet — compress() must be called before getMethod()",
            )
        })
    }
}

impl Display for MethodState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0.get() {
            Some(method) => method.fmt(f),
            None => f.write_str("UNDETERMINED"),
        }
    }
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
            return Err(io::Error::new(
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
