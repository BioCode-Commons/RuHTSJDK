//! Read encoder flags and shared format-specific settings.
#![allow(non_snake_case)]

use super::super::HtsEncoderOptions;
use crate::htsjdk::{
    beta::codecs::reads::{bam::BAMEncoderOptions, cram::CRAMEncoderOptions},
    io::HtsPathError,
    utils::{ValidationError, ValidationUtils},
};

use std::{cell::Cell, rc::Rc};

/// The retained handle observes presorting changes made before setHeader.
#[derive(Clone)]
pub struct ReadsEncoderOptions {
    pre_sorted: Rc<Cell<bool>>,
    bam: BAMEncoderOptions,
    cram: CRAMEncoderOptions,
}
impl HtsEncoderOptions for ReadsEncoderOptions {}
impl ReadsEncoderOptions {
    pub fn new() -> Result<Self, HtsPathError> {
        Ok(Self {
            pre_sorted: Rc::new(Cell::new(false)),
            bam: BAMEncoderOptions::new()?,
            cram: CRAMEncoderOptions::new(),
        })
    }
    pub fn isPreSorted(&self) -> bool {
        self.pre_sorted.get()
    }
    pub fn setPreSorted(&mut self, pre_sorted: bool) -> &mut Self {
        self.pre_sorted.set(pre_sorted);
        self
    }
    pub fn getBAMEncoderOptions(&self) -> &BAMEncoderOptions {
        &self.bam
    }
    pub fn setBAMEncoderOptions(
        &mut self,
        options: impl Into<Option<BAMEncoderOptions>>,
    ) -> Result<&mut Self, ValidationError> {
        // Both validation messages use the decoder names in HTSJDK.
        self.bam = ValidationUtils::nonNullNamed(options.into(), "bamDecoderOptions")?;
        Ok(self)
    }
    pub fn getCRAMEncoderOptions(&self) -> &CRAMEncoderOptions {
        &self.cram
    }
    pub fn setCRAMEncoderOptions(
        &mut self,
        options: impl Into<Option<CRAMEncoderOptions>>,
    ) -> Result<&mut Self, ValidationError> {
        self.cram = ValidationUtils::nonNullNamed(options.into(), "cramDecoderOptions")?;
        Ok(self)
    }
}
