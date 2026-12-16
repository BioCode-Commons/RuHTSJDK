//! CRAM output uses the same reference selection rules as CRAM input.
#![allow(non_snake_case)]

use super::{CRAMDecoderOptions, CRAMOptionsError, PluginReferenceSource};
use crate::htsjdk::io::IOPath;
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct CRAMEncoderOptions(CRAMDecoderOptions);

impl CRAMEncoderOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn getReferenceSource(&self) -> Option<PluginReferenceSource> {
        self.0.getReferenceSource()
    }
    pub fn setReferenceSource(
        &self,
        source: impl Into<Option<PluginReferenceSource>>,
    ) -> Result<&Self, CRAMOptionsError> {
        self.0.setReferenceSource(source)?;
        Ok(self)
    }
    pub fn getReferencePath(&self) -> Option<Arc<dyn IOPath + Send + Sync>> {
        self.0.getReferencePath()
    }
    pub fn setReferencePath(
        &self,
        path: Option<Arc<dyn IOPath + Send + Sync>>,
    ) -> Result<&Self, CRAMOptionsError> {
        self.0.setReferencePath(path)?;
        Ok(self)
    }
}
