//! BAM input settings. Cloning the handle preserves updates made through
//! the enclosing ReadsDecoderOptions object.
#![allow(non_snake_case)]

use crate::htsjdk::{
    samtools::{
        util::{zip::InflaterFactory, BlockGunzipper},
        Defaults,
    },
    utils::{ValidationError, ValidationUtils},
};
use std::{cell::Cell, rc::Rc};

struct State {
    inflater: Cell<InflaterFactory>,
    asynchronous: Cell<bool>,
    crc: Cell<bool>,
}

#[derive(Clone)]
pub struct BAMDecoderOptions(Rc<State>);

impl Default for BAMDecoderOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl BAMDecoderOptions {
    pub fn new() -> Self {
        Self(Rc::new(State {
            inflater: Cell::new(BlockGunzipper::getDefaultInflaterFactory()),
            asynchronous: Cell::new(Defaults::USE_ASYNC_IO_READ_FOR_SAMTOOLS),
            crc: Cell::new(false),
        }))
    }
    pub fn getInflaterFactory(&self) -> InflaterFactory {
        self.0.inflater.get()
    }
    pub fn setInflaterFactory(
        &self,
        factory: impl Into<Option<InflaterFactory>>,
    ) -> Result<&Self, ValidationError> {
        let value = ValidationUtils::nonNullNamed(factory.into(), "InflaterFactory")?;
        self.0.inflater.set(value);
        Ok(self)
    }
    pub fn isAsyncIO(&self) -> bool {
        self.0.asynchronous.get()
    }
    pub fn setAsyncIO(&self, enabled: bool) -> &Self {
        self.0.asynchronous.set(enabled);
        self
    }
    pub fn isValidateCRCChecksums(&self) -> bool {
        self.0.crc.get()
    }
    pub fn setValidateCRCChecksums(&self, enabled: bool) -> &Self {
        self.0.crc.set(enabled);
        self
    }
}
