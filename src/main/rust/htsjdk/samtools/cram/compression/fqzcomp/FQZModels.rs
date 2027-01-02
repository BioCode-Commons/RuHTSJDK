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
        let quality = vec![ByteModel::new(params.getMaxSymbol() + 1)?; 1 << 16];
        Self::with_quality(params, quality)
    }

    // Only the decoder uses an initially empty quality model. A context
    // starts from an independent copy of the same model on its first use.
    pub(super) fn for_decode(params: &FQZParams) -> io::Result<(Self, ByteModel)> {
        let base = ByteModel::new(params.getMaxSymbol() + 1)?;
        let quality = vec![ByteModel::new(0)?; 1 << 16];
        Ok((Self::with_quality(params, quality)?, base))
    }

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
    pub(crate) fn getQualityMut(&mut self) -> &mut [ByteModel] {
        &mut self.quality
    }
    pub fn getLength(&self) -> &[ByteModel] {
        &self.length
    }
    pub(crate) fn getLengthMut(&mut self) -> &mut [ByteModel] {
        &mut self.length
    }
    pub fn getReverse(&self) -> &ByteModel {
        &self.reverse
    }
    pub(crate) fn getReverseMut(&mut self) -> &mut ByteModel {
        &mut self.reverse
    }
    pub fn getDuplicate(&self) -> &ByteModel {
        &self.duplicate
    }
    pub(crate) fn getDuplicateMut(&mut self) -> &mut ByteModel {
        &mut self.duplicate
    }
    pub fn getSelector(&self) -> Option<&ByteModel> {
        self.selector.as_ref()
    }
    pub(crate) fn getSelectorMut(&mut self) -> Option<&mut ByteModel> {
        self.selector.as_mut()
    }
}
