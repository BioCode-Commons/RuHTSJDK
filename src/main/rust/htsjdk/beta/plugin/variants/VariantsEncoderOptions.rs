//! Output controls for variant plugins.
#![allow(non_snake_case)]

use super::super::HtsEncoderOptions;
use crate::htsjdk::samtools::Defaults;

use std::sync::{
    atomic::{AtomicBool, AtomicI32, Ordering::Relaxed},
    Arc,
};

/// Encoders keep a handle to the caller's options until the writer is built.
/// A writer that has already received its header keeps its original settings.
pub struct VariantsEncoderOptions {
    state: Arc<OptionsState>,
}
struct OptionsState {
    sites_only: AtomicBool,
    full_format: AtomicBool,
    allow_missing: AtomicBool,
    asynchronous: AtomicBool,
    buffer_size: AtomicI32,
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
            state: Arc::new(OptionsState {
                sites_only: AtomicBool::new(false),
                full_format: AtomicBool::new(false),
                allow_missing: AtomicBool::new(false),
                asynchronous: AtomicBool::new(false),
                buffer_size: AtomicI32::new(Defaults::NON_ZERO_BUFFER_SIZE),
            }),
        }
    }
    pub(crate) fn shared(&self) -> Self {
        Self {
            state: Arc::clone(&self.state),
        }
    }
    pub fn getBufferSize(&self) -> i32 {
        self.state.buffer_size.load(Relaxed)
    }
    pub fn setBuffer(&mut self, size: i32) -> &mut Self {
        self.state.buffer_size.store(size, Relaxed);
        self
    }
    pub fn isWriteSitesOnly(&self) -> bool {
        self.state.sites_only.load(Relaxed)
    }
    pub fn setWriteSitesOnly(&mut self, enabled: bool) -> &mut Self {
        self.state.sites_only.store(enabled, Relaxed);
        self
    }
    pub fn isAllowFieldsMissingFromHeader(&self) -> bool {
        self.state.allow_missing.load(Relaxed)
    }
    pub fn setAllowFieldsMissingFromHeader(&mut self, enabled: bool) -> &mut Self {
        self.state.allow_missing.store(enabled, Relaxed);
        self
    }
    pub fn isAsyncIO(&self) -> bool {
        self.state.asynchronous.load(Relaxed)
    }
    pub fn setAsyncIO(&mut self, enabled: bool) -> &mut Self {
        self.state.asynchronous.store(enabled, Relaxed);
        self
    }
    pub fn isWriteFullFormatField(&self) -> bool {
        self.state.full_format.load(Relaxed)
    }
    pub fn setWriteFullFormatField(&mut self, enabled: bool) -> &mut Self {
        self.state.full_format.store(enabled, Relaxed);
        self
    }
}
