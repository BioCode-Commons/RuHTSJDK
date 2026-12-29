//! Independent adaptive arithmetic models for every FQZComp context.
#![allow(non_snake_case)]
use super::super::range::ByteModel;
use super::FQZParams;
use std::io;

#[derive(Debug)]
pub struct FQZModels {
    quality: Vec<ByteModel>,
    length: Vec<ByteModel>,
    reverse: ByteModel,
    duplicate: ByteModel,
    selector: Option<ByteModel>,
}
impl FQZModels {
    pub fn new(params: &FQZParams) -> io::Result<Self> {
        Self::with_quality(
            params,
            vec![ByteModel::new(params.getMaxSymbol() + 1)?; 1 << 16],
        )
    }
    // Equivalence: EQH-CRAM-CONTEXTS
    // The block decoder only visits a subset of the 16-bit contexts.
    // Keep the public constructor's fully materialized model array.
    pub(super) fn for_block(params: &FQZParams) -> io::Result<Self> {
        Self::with_quality(params, Vec::new())
    }
    // Equivalence: EQH-CRAM-CONTEXTS
    fn with_quality(params: &FQZParams, quality: Vec<ByteModel>) -> io::Result<Self> {
        let length = vec![ByteModel::new(256)?; 4];
        let selector = if params.getMaxSelector() > 0 {
            Some(ByteModel::new(params.getMaxSelector() + 1)?)
        } else {
            None
        };
        Ok(Self {
            quality,
            length,
            reverse: ByteModel::new(2)?,
            duplicate: ByteModel::new(2)?,
            selector,
        })
    }
    pub fn getQuality(&self) -> &[ByteModel] {
        &self.quality
    }
    pub fn getQualityMut(&mut self) -> &mut [ByteModel] {
        &mut self.quality
    }
    pub fn getLength(&self) -> &[ByteModel] {
        &self.length
    }
    pub fn getLengthMut(&mut self) -> &mut [ByteModel] {
        &mut self.length
    }
    pub fn getReverse(&self) -> &ByteModel {
        &self.reverse
    }
    pub fn getReverseMut(&mut self) -> &mut ByteModel {
        &mut self.reverse
    }
    pub fn getDuplicate(&self) -> &ByteModel {
        &self.duplicate
    }
    pub fn getDuplicateMut(&mut self) -> &mut ByteModel {
        &mut self.duplicate
    }
    pub fn getSelector(&self) -> Option<&ByteModel> {
        self.selector.as_ref()
    }
    pub fn getSelectorMut(&mut self) -> Option<&mut ByteModel> {
        self.selector.as_mut()
    }
}
