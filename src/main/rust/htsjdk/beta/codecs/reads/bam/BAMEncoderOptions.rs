//! BAM output settings. Clones retain the same mutable option state.
//! Compression levels and buffer sizes are stored without validation.
#![allow(non_snake_case)]

use crate::htsjdk::{
    io::{HtsPath, HtsPathError, IOPath},
    samtools::{
        util::{zip::DeflaterFactory, AbstractAsyncWriter, BlockCompressedOutputStream, IOUtil},
        Defaults,
    },
    utils::{ValidationError, ValidationUtils},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

type Path = Arc<dyn IOPath + Send + Sync>;
struct State {
    buffer_size: Cell<i32>,
    asynchronous: Cell<bool>,
    async_buffer_size: Cell<i32>,
    temp_dir: RefCell<Path>,
    level: Cell<i32>,
    max_records: Cell<i32>,
    deflater: Cell<Option<DeflaterFactory>>,
}

#[derive(Clone)]
pub struct BAMEncoderOptions(Rc<State>);

impl BAMEncoderOptions {
    /// Spelling retained from the Java constant.
    pub const DEAFULT_MAX_RECORDS_IN_RAM: i32 = 500000;

    pub fn new() -> Result<Self, HtsPathError> {
        let directory = IOUtil::getDefaultTmpDirPath();
        let path = HtsPath::new(&directory.to_string_lossy())?;
        Ok(Self(Rc::new(State {
            buffer_size: Cell::new(Defaults::BUFFER_SIZE),
            asynchronous: Cell::new(Defaults::USE_ASYNC_IO_WRITE_FOR_SAMTOOLS),
            async_buffer_size: Cell::new(AbstractAsyncWriter::<()>::DEFAULT_QUEUE_SIZE),
            temp_dir: RefCell::new(Arc::new(path)),
            level: Cell::new(BlockCompressedOutputStream::getDefaultCompressionLevel()),
            max_records: Cell::new(Self::DEAFULT_MAX_RECORDS_IN_RAM),
            deflater: Cell::new(Some(
                BlockCompressedOutputStream::getDefaultDeflaterFactory(),
            )),
        })))
    }
    pub fn getOutputBufferSize(&self) -> i32 {
        self.0.buffer_size.get()
    }
    pub fn setOutputBufferSize(&self, size: i32) -> &Self {
        self.0.buffer_size.set(size);
        self
    }
    pub fn isAsyncIO(&self) -> bool {
        self.0.asynchronous.get()
    }
    pub fn setAsyncIO(&self, enabled: bool) -> &Self {
        self.0.asynchronous.set(enabled);
        self
    }
    pub fn getAsyncOutputBufferSize(&self) -> i32 {
        self.0.async_buffer_size.get()
    }
    pub fn setAsyncOutputBufferSize(&self, size: i32) -> &Self {
        self.0.async_buffer_size.set(size);
        self
    }
    pub fn getTemporaryDirectory(&self) -> Path {
        self.0.temp_dir.borrow().clone()
    }
    pub fn setTemporaryDirectory(&self, path: Option<Path>) -> Result<&Self, ValidationError> {
        let directory = ValidationUtils::nonNullNamed(path, "tempDirPath")?;
        self.0.temp_dir.replace(directory);
        Ok(self)
    }
    pub fn getCompressionLevel(&self) -> i32 {
        self.0.level.get()
    }
    pub fn setCompressionLevel(&self, level: i32) -> &Self {
        self.0.level.set(level);
        self
    }
    pub fn getMaxRecordsInRAM(&self) -> i32 {
        self.0.max_records.get()
    }
    pub fn setMaxRecordsInRAM(&self, max_records: i32) -> &Self {
        self.0.max_records.set(max_records);
        self
    }
    pub fn getDeflaterFactory(&self) -> Option<DeflaterFactory> {
        self.0.deflater.get()
    }
    pub fn setDeflaterFactory(&self, factory: impl Into<Option<DeflaterFactory>>) -> &Self {
        self.0.deflater.set(factory.into());
        self
    }
}
