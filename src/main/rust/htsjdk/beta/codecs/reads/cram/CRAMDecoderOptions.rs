//! Shared CRAM reference settings. A plugin can supply a diagnostic name
//! for its source in place of a Java object identity string.
#![allow(non_snake_case)]

use crate::htsjdk::{
    io::IOPath,
    samtools::{
        cram::r#ref::{CRAMReferenceSource, ReferenceBases},
        SAMSequenceRecord,
    },
};
use std::{cell::RefCell, fmt, rc::Rc, sync::Arc};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CRAMOptionsError(String);
impl CRAMOptionsError {
    pub fn className(&self) -> &'static str {
        "java.lang.IllegalStateException"
    }
    pub fn getMessage(&self) -> &str {
        &self.0
    }
}
impl fmt::Display for CRAMOptionsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
impl std::error::Error for CRAMOptionsError {}

/// Clones refer to the same source and preserve its caches and cursor.
#[derive(Clone)]
pub struct PluginReferenceSource {
    source: Rc<RefCell<dyn CRAMReferenceSource>>,
    description: Rc<str>,
}
impl PluginReferenceSource {
    pub fn new<S: CRAMReferenceSource + 'static>(source: S) -> Self {
        Self::withDescription(source, std::any::type_name::<S>())
    }
    pub fn withDescription(
        source: impl CRAMReferenceSource + 'static,
        description: impl Into<Rc<str>>,
    ) -> Self {
        Self {
            source: Rc::new(RefCell::new(source)),
            description: description.into(),
        }
    }
    pub fn sameSource(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.source, &other.source)
    }
}
impl fmt::Display for PluginReferenceSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.description)
    }
}
impl CRAMReferenceSource for PluginReferenceSource {
    fn regionError(&self, message: String) -> std::io::Error {
        match self.source.try_borrow() {
            Ok(source) => source.regionError(message),
            Err(_) => std::io::Error::new(std::io::ErrorKind::InvalidData, message),
        }
    }
    fn getReferenceSnapshot(
        &mut self,
        sequence: &SAMSequenceRecord,
    ) -> Result<Option<Arc<Vec<u8>>>, String> {
        self.source
            .try_borrow_mut()
            .map_err(|e| e.to_string())?
            .getReferenceSnapshot(sequence)
    }
    fn getReferenceBases(
        &mut self,
        sequence: &SAMSequenceRecord,
        try_name_variants: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        self.source
            .try_borrow_mut()
            .map_err(|e| e.to_string())?
            .getReferenceBases(sequence, try_name_variants)
    }
    fn getReferenceBasesByRegion(
        &mut self,
        sequence: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<Vec<u8>>, String> {
        self.source
            .try_borrow_mut()
            .map_err(|e| e.to_string())?
            .getReferenceBasesByRegion(sequence, start, length)
    }
    fn regionBases(
        &mut self,
        sequence: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<ReferenceBases>, String> {
        self.source
            .try_borrow_mut()
            .map_err(|e| e.to_string())?
            .regionBases(sequence, start, length)
    }
}

type Path = Arc<dyn IOPath + Send + Sync>;

#[derive(Clone, Default)]
enum Choice {
    #[default]
    Unset,
    Path(Path),
    Source(PluginReferenceSource),
}

#[derive(Clone, Default)]
pub struct CRAMDecoderOptions(Rc<RefCell<Choice>>);

impl CRAMDecoderOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn getReferenceSource(&self) -> Option<PluginReferenceSource> {
        match &*self.0.borrow() {
            Choice::Source(source) => Some(source.clone()),
            _ => None,
        }
    }
    pub fn setReferenceSource(
        &self,
        source: impl Into<Option<PluginReferenceSource>>,
    ) -> Result<&Self, CRAMOptionsError> {
        if let Some(path) = self.getReferencePath() {
            return Err(CRAMOptionsError(format!(
                "Reference source and reference path are mutually exclusive. Reference path already has value {}.",
                path.getRawInputString()
            )));
        }
        self.0
            .replace(source.into().map_or(Choice::Unset, Choice::Source));
        Ok(self)
    }
    pub fn getReferencePath(&self) -> Option<Path> {
        match &*self.0.borrow() {
            Choice::Path(path) => Some(path.clone()),
            _ => None,
        }
    }
    pub fn setReferencePath(&self, path: Option<Path>) -> Result<&Self, CRAMOptionsError> {
        if let Some(source) = self.getReferenceSource() {
            return Err(CRAMOptionsError(format!(
                "Reference path and reference source are mutually exclusive. Reference source already has value {source}."
            )));
        }
        self.0.replace(path.map_or(Choice::Unset, Choice::Path));
        Ok(self)
    }
}
