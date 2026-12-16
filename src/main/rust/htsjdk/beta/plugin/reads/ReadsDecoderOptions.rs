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
    cell::{Cell, OnceCell},
    io::{self, Read, Seek},
    rc::Rc,
    sync::Arc,
};

/// Readable, seekable channel transferred to a decoder.
pub trait SeekableByteChannel: Read + Seek + Send {}
impl<T: Read + Seek + Send> SeekableByteChannel for T {}

pub type ChannelTransformer = Arc<
    dyn Fn(Box<dyn SeekableByteChannel>) -> io::Result<Box<dyn SeekableByteChannel>> + Send + Sync,
>;

// The public option getters return borrowed references. Replacing an option
// through a cloned handle must leave existing borrows valid while exposing the
// replacement on subsequent calls. Keep old values only while handles are
// shared, reclaiming them on the next unshared write or final drop.
struct Setting<T> {
    value: T,
    next: OnceCell<Box<Setting<T>>>,
}

impl<T> Drop for Setting<T> {
    fn drop(&mut self) {
        let mut next = self.next.take();
        while let Some(mut item) = next {
            next = item.next.take();
        }
    }
}

#[derive(Clone)]
pub(super) struct SharedSetting<T>(Rc<Setting<T>>);

impl<T> SharedSetting<T> {
    pub(super) fn new(value: T) -> Self {
        Self(Rc::new(Setting {
            value,
            next: OnceCell::new(),
        }))
    }
    fn latest(&self) -> &Setting<T> {
        let mut item = self.0.as_ref();
        while let Some(next) = item.next.get() {
            item = next;
        }
        item
    }
    pub(super) fn get(&self) -> &T {
        &self.latest().value
    }
    pub(super) fn set(&mut self, value: T) {
        let replacement = Setting {
            value,
            next: OnceCell::new(),
        };
        if let Some(unique) = Rc::get_mut(&mut self.0) {
            *unique = replacement;
        } else {
            self.latest().next.get_or_init(|| Box::new(replacement));
        }
    }
}

struct DecoderFlags {
    validation: Cell<ValidationStringency>,
    eager: Cell<bool>,
    cache: Cell<bool>,
    mapped: Cell<bool>,
}

/// Clones observe updates to the same options object. A reader that has
/// already been opened retains the settings used when it was constructed.
#[derive(Clone)]
pub struct ReadsDecoderOptions {
    flags: Rc<DecoderFlags>,
    reads: SharedSetting<Option<ChannelTransformer>>,
    index: SharedSetting<Option<ChannelTransformer>>,
    bam: SharedSetting<BAMDecoderOptions>,
    cram: SharedSetting<CRAMDecoderOptions>,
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
            flags: Rc::new(DecoderFlags {
                validation: Cell::new(ValidationStringency::STRICT),
                eager: Cell::new(false),
                cache: Cell::new(false),
                mapped: Cell::new(true),
            }),
            reads: SharedSetting::new(None),
            index: SharedSetting::new(None),
            bam: SharedSetting::new(BAMDecoderOptions::new()),
            cram: SharedSetting::new(CRAMDecoderOptions::new()),
        }
    }
    pub fn getValidationStringency(&self) -> ValidationStringency {
        self.flags.validation.get()
    }
    pub fn setValidationStringency(
        &mut self,
        value: impl Into<Option<ValidationStringency>>,
    ) -> Result<&mut Self, ValidationError> {
        self.flags.validation.set(ValidationUtils::nonNullNamed(
            value.into(),
            "validationStringency",
        )?);
        Ok(self)
    }
    pub fn isDecodeEagerly(&self) -> bool {
        self.flags.eager.get()
    }
    pub fn setDecodeEagerly(&mut self, value: bool) -> &mut Self {
        self.flags.eager.set(value);
        self
    }
    pub fn isFileBasedIndexCached(&self) -> bool {
        self.flags.cache.get()
    }
    pub fn setFileBasedIndexCached(&mut self, value: bool) -> &mut Self {
        self.flags.cache.set(value);
        self
    }
    pub fn isMemoryMapIndexes(&self) -> bool {
        self.flags.mapped.get()
    }
    pub fn setMemoryMapIndexes(&mut self, value: bool) -> &mut Self {
        self.flags.mapped.set(value);
        self
    }
    pub fn getBAMDecoderOptions(&self) -> &BAMDecoderOptions {
        self.bam.get()
    }
    pub fn setBAMDecoderOptions(
        &mut self,
        value: impl Into<Option<BAMDecoderOptions>>,
    ) -> Result<&mut Self, ValidationError> {
        self.bam.set(ValidationUtils::nonNullNamed(
            value.into(),
            "bamDecoderOptions",
        )?);
        Ok(self)
    }
    pub fn getCRAMDecoderOptions(&self) -> &CRAMDecoderOptions {
        self.cram.get()
    }
    pub fn setCRAMDecoderOptions(
        &mut self,
        value: impl Into<Option<CRAMDecoderOptions>>,
    ) -> Result<&mut Self, ValidationError> {
        self.cram.set(ValidationUtils::nonNullNamed(
            value.into(),
            "cramDecoderOptions",
        )?);
        Ok(self)
    }
    pub fn getReadsChannelTransformer(&self) -> Option<&ChannelTransformer> {
        self.reads.get().as_ref()
    }
    pub fn setReadsChannelTransformer(
        &mut self,
        transformer: Option<ChannelTransformer>,
    ) -> &mut Self {
        self.reads.set(transformer);
        self
    }
    pub fn getIndexChannelTransformer(&self) -> Option<&ChannelTransformer> {
        self.index.get().as_ref()
    }
    pub fn setIndexChannelTransformer(
        &mut self,
        transformer: Option<ChannelTransformer>,
    ) -> &mut Self {
        self.index.set(transformer);
        self
    }
}
