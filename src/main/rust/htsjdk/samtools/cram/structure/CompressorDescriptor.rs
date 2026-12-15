//! Block compression method and optional integer argument. This record does
//! not instantiate or validate a particular compressor.
#![allow(non_snake_case)]
use super::block::BlockCompressionMethod;
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct CompressorDescriptor {
    method: BlockCompressionMethod,
    arg: i32,
}

impl CompressorDescriptor {
    pub const fn new(method: BlockCompressionMethod) -> Self {
        // ExternalCompressor.NO_COMPRESSION_ARG
        Self::withArg(method, -1)
    }
    pub const fn withArg(method: BlockCompressionMethod, arg: i32) -> Self {
        Self { method, arg }
    }
    pub const fn method(&self) -> BlockCompressionMethod {
        self.method
    }
    pub const fn arg(&self) -> i32 {
        self.arg
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub const fn hashCode(&self) -> i32 {
        self.method
            .hashCode()
            .wrapping_mul(31)
            .wrapping_add(self.arg)
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for CompressorDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "CompressorDescriptor[method={}, arg={}]",
            self.method, self.arg
        )
    }
}
