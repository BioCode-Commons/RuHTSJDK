//! Read decoder configuration. Each channel transformer can be invoked
//! repeatedly on independent, owned file channels.
#![allow(non_snake_case)]

use super::super::HtsDecoderOptions;
use crate::htsjdk::{
    beta::codecs::reads::{bam::BAMDecoderOptions, cram::CRAMDecoderOptions},
    samtools::ValidationStringency,
    utils::{ValidationError, ValidationUtils},
};
use std::{
    io::{self, Read, Seek},
    sync::Arc,
};

/// Readable, seekable channel transferred to a decoder.
pub trait SeekableByteChannel: Read + Seek + Send {}
impl<T: Read + Seek + Send> SeekableByteChannel for T {}

pub type ChannelTransformer = Arc<
    dyn Fn(Box<dyn SeekableByteChannel>) -> io::Result<Box<dyn SeekableByteChannel>> + Send + Sync,
>;

/// Cloning captures the reader settings and shares the format-specific
/// options and channel transformers with the original.
#[derive(Clone)]
pub struct ReadsDecoderOptions {
    validation: ValidationStringency,
    eager: bool,
    cache: bool,
    mapped: bool,
    reads: Option<ChannelTransformer>,
    index: Option<ChannelTransformer>,
    bam: BAMDecoderOptions,
    cram: CRAMDecoderOptions,
}
impl HtsDecoderOptions for ReadsDecoderOptions {}
impl Default for ReadsDecoderOptions {
    fn default() -> Self {
        Self::new()
    }
}
impl ReadsDecoderOptions {
    pub fn new() -> Self {
        Self {
            validation: ValidationStringency::STRICT,
            eager: false,
            cache: false,
            mapped: true,
            reads: None,
            index: None,
            bam: BAMDecoderOptions::new(),
            cram: CRAMDecoderOptions::new(),
        }
    }
    pub fn getValidationStringency(&self) -> ValidationStringency {
        self.validation
    }
    pub fn setValidationStringency(
        &mut self,
        value: impl Into<Option<ValidationStringency>>,
    ) -> Result<&mut Self, ValidationError> {
        self.validation = ValidationUtils::nonNullNamed(value.into(), "validationStringency")?;
        Ok(self)
    }
    pub fn isDecodeEagerly(&self) -> bool {
        self.eager
    }
    pub fn setDecodeEagerly(&mut self, value: bool) -> &mut Self {
        self.eager = value;
        self
    }
    pub fn isFileBasedIndexCached(&self) -> bool {
        self.cache
    }
    pub fn setFileBasedIndexCached(&mut self, value: bool) -> &mut Self {
        self.cache = value;
        self
    }
    pub fn isMemoryMapIndexes(&self) -> bool {
        self.mapped
    }
    pub fn setMemoryMapIndexes(&mut self, value: bool) -> &mut Self {
        self.mapped = value;
        self
    }
    pub fn getBAMDecoderOptions(&self) -> &BAMDecoderOptions {
        &self.bam
    }
    pub fn setBAMDecoderOptions(
        &mut self,
        value: impl Into<Option<BAMDecoderOptions>>,
    ) -> Result<&mut Self, ValidationError> {
        self.bam = ValidationUtils::nonNullNamed(value.into(), "bamDecoderOptions")?;
        Ok(self)
    }
    pub fn getCRAMDecoderOptions(&self) -> &CRAMDecoderOptions {
        &self.cram
    }
    pub fn setCRAMDecoderOptions(
        &mut self,
        value: impl Into<Option<CRAMDecoderOptions>>,
    ) -> Result<&mut Self, ValidationError> {
        self.cram = ValidationUtils::nonNullNamed(value.into(), "cramDecoderOptions")?;
        Ok(self)
    }
    pub fn getReadsChannelTransformer(&self) -> Option<&ChannelTransformer> {
        self.reads.as_ref()
    }
    pub fn setReadsChannelTransformer(
        &mut self,
        transformer: Option<ChannelTransformer>,
    ) -> &mut Self {
        self.reads = transformer;
        self
    }
    pub fn getIndexChannelTransformer(&self) -> Option<&ChannelTransformer> {
        self.index.as_ref()
    }
    pub fn setIndexChannelTransformer(
        &mut self,
        transformer: Option<ChannelTransformer>,
    ) -> &mut Self {
        self.index = transformer;
        self
    }
}
