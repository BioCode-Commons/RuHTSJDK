//! Output controls for variant plugins.
#![allow(non_snake_case)]

use super::super::HtsEncoderOptions;
use crate::htsjdk::samtools::Defaults;

pub struct VariantsEncoderOptions {
    sites_only: bool,
    full_format: bool,
    allow_missing: bool,
    asynchronous: bool,
    buffer_size: i32,
}
impl HtsEncoderOptions for VariantsEncoderOptions {}
impl Default for VariantsEncoderOptions {
    fn default() -> Self {
        Self::new()
    }
}
impl VariantsEncoderOptions {
    pub fn new() -> Self {
        Self {
            sites_only: false,
            full_format: false,
            allow_missing: false,
            asynchronous: false,
            buffer_size: Defaults::NON_ZERO_BUFFER_SIZE,
        }
    }
    pub fn getBufferSize(&self) -> i32 {
        self.buffer_size
    }
    pub fn setBuffer(&mut self, size: i32) -> &mut Self {
        self.buffer_size = size;
        self
    }
    pub fn isWriteSitesOnly(&self) -> bool {
        self.sites_only
    }
    pub fn setWriteSitesOnly(&mut self, enabled: bool) -> &mut Self {
        self.sites_only = enabled;
        self
    }
    pub fn isAllowFieldsMissingFromHeader(&self) -> bool {
        self.allow_missing
    }
    pub fn setAllowFieldsMissingFromHeader(&mut self, enabled: bool) -> &mut Self {
        self.allow_missing = enabled;
        self
    }
    pub fn isAsyncIO(&self) -> bool {
        self.asynchronous
    }
    pub fn setAsyncIO(&mut self, enabled: bool) -> &mut Self {
        self.asynchronous = enabled;
        self
    }
    pub fn isWriteFullFormatField(&self) -> bool {
        self.full_format
    }
    pub fn setWriteFullFormatField(&mut self, enabled: bool) -> &mut Self {
        self.full_format = enabled;
        self
    }
}
