//! FQZComp version 5 block decoding with per-record context updates.
#![allow(non_snake_case)]
use super::super::{
    range::{ByteModel, RangeCoder},
    CompressionUtils,
};
use super::{FQZModels, FQZParam, FQZParams, FQZState, FQZUtils};
use crate::htsjdk::samtools::{
    cram::{thrown, CRAMException},
    util::heap_limit,
};
use std::io::{self, ErrorKind};

#[derive(Clone, Copy, Debug, Default)]
pub struct FQZCompDecode;
impl FQZCompDecode {
    pub const fn new() -> Self {
        Self
    }

    pub fn uncompress(mut data: &[u8]) -> io::Result<Vec<u8>> {
        Self::uncompressBuffer(&mut data)
    }

    /// Advance the remaining buffer through all bytes consumed by the
    /// parameter table and the adaptive range coder.
    pub fn uncompressBuffer(data: &mut &[u8]) -> io::Result<Vec<u8>> {
        Self::decode::<false>(data, 0)
    }

    // See EQH-CRAM-AHEAD. Never let a prediction allocate based on an
    // unchecked size, or fill all 65536 contexts with large models.
    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn predict(mut data: &[u8], expected: usize) -> io::Result<Vec<u8>> {
        Self::decode::<true>(&mut data, expected)
    }

    fn decode<const AHEAD: bool>(data: &mut &[u8], expected: usize) -> io::Result<Vec<u8>> {
        let size = CompressionUtils::readUint7(data)?;
        if AHEAD && size as usize != expected {
            return Err(ErrorKind::Unsupported.into());
        }
        let mut model_bytes = 6 * 1024 * 1024usize;
        let version = FQZUtils::byte(data)?;
        if version != 5 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                CRAMException::withMessage(format!(
                    "Invalid FQZComp format version number: {version}"
                )),
            ));
        }
        let mut params = FQZParams::new(data)?;
        let initial = ByteModel::new(params.getMaxSymbol() + 1)?;
        let mut quality_models = vec![None; 1 << 16];
        let mut models = FQZModels::for_block(&params)?;
        let mut state = FQZState::new();
        let mut coder = RangeCoder::new();
        coder.rangeDecodeStart(data)?;
        if size < 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("capacity < 0: ({size} < 0)"),
            ));
        }
        heap_limit::check(size as usize)?;
        let mut output = Vec::with_capacity((size as usize).min(65536));
        let mut last = 0;
        while output.len() < size as usize {
            if state.getBases() == 0 {
                if AHEAD && state.getReadOrdinal() >= 10000 {
                    return Err(ErrorKind::Unsupported.into());
                }
                state.resizeArrays(state.getReadOrdinal());
                state.setContext(0);
                Self::decodeFQZNewRecord(data, &mut coder, &mut models, &mut params, &mut state)?;
                let length = state.getRecordLength();
                let ordinal = state.getReadOrdinal() as usize;
                if state.getIsDuplicate() {
                    let n = length as usize;
                    let begin = output.len().checked_sub(n).ok_or_else(bounds)?;
                    if n > size as usize - output.len() {
                        return Err(bounds());
                    }
                    output.extend_from_within(begin..);
                    state.setBases(0);
                    state.setContext(0);
                    state.setIsDuplicate(false);
                    state.getQualityLengthArrayMut()[ordinal - 1] = length;
                    continue;
                }
                state.resizeArrays(state.getReadOrdinal());
                state.getQualityLengthArrayMut()[ordinal - 1] = length;
                last = state.getContext();
            }
            if AHEAD && quality_models[last as usize].is_none() {
                model_bytes = model_bytes
                    .checked_sub(size_of_val(initial.data.as_ref()) + 32)
                    .ok_or(ErrorKind::Unsupported)?;
            }
            let quality = quality_models[last as usize]
                .get_or_insert_with(|| initial.clone())
                .modelDecode(data, &mut coder)?;
            let block = &params.getFQZParamList()[state.getSelectorTable() as usize];
            let value = if block.isDoQmap() {
                at(block.getQualityMap(), quality)?
            } else {
                quality
            };
            output.push(value as u8);
            last = Self::fqzUpdateContext(block, &mut state, quality)?;
            state.setContext(last);
        }
        if params.getFQZFlags().doReverse() {
            Self::reverseQualities(&mut output, size, &state)?;
        }
        Ok(output)
    }

    /// Decode selector, record length, reversal and duplication markers.
    /// A negative fixed length caches the length read from the first record.
    pub fn decodeFQZNewRecord(
        data: &mut &[u8],
        coder: &mut RangeCoder<'_>,
        model: &mut FQZModels,
        params: &mut FQZParams,
        state: &mut FQZState,
    ) -> io::Result<()> {
        let selector = if params.getMaxSelector() > 0 {
            model
                .getSelectorMut()
                .ok_or_else(null)?
                .modelDecode(data, coder)?
        } else {
            0
        };
        state.setSelector(selector);
        let index = at(params.getSelectorTable(), selector)?;
        state.setSelectorTable(index);
        let reverse = params.getFQZFlags().doReverse();
        let blocks = params.getFQZParamListMut();
        let count = blocks.len();
        let block = blocks.get_mut(index as usize).ok_or_else(|| {
            let text = format!("Index {index} out of bounds for length {count}");
            thrown::list_index(ErrorKind::InvalidInput, text)
        })?;
        let length = if block.getFixedLen() >= 0 {
            let mut bytes = [0; 4];
            for (slot, model) in bytes.iter_mut().zip(model.getLengthMut()) {
                *slot = model.modelDecode(data, coder)? as u8;
            }
            let length = i32::from_le_bytes(bytes);
            if block.getFixedLen() > 0 {
                block.setFixedLen(length.wrapping_neg());
            }
            length
        } else {
            block.getFixedLen().wrapping_neg()
        };
        state.setRecordLength(length);
        if reverse {
            let ordinal = state.getReadOrdinal();
            let value = model.getReverseMut().modelDecode(data, coder)? != 0;
            let array = state.getReverseArrayMut();
            let count = array.len();
            *array
                .get_mut(ordinal as usize)
                .ok_or_else(|| FQZUtils::bounds(ordinal, count))? = value;
        }
        state.setIsDuplicate(false);
        if block.isDoDedup() {
            state.setIsDuplicate(model.getDuplicateMut().modelDecode(data, coder)? != 0);
        }
        state.setBases(length);
        state.setDelta(0);
        state.setQualityContext(0);
        state.setPreviousQuality(0);
        state.setReadOrdinal(state.getReadOrdinal().wrapping_add(1));
        Ok(())
    }

    #[inline]
    pub fn fqzUpdateContext(
        params: &FQZParam,
        state: &mut FQZState,
        quality: i32,
    ) -> io::Result<i32> {
        let history = (state.getQualityContext() << params.getQualityContextShift())
            .wrapping_add(at(params.getQualityContextTable(), quality)?);
        state.setQualityContext(history);
        let mask = (1 << params.getQualityContextBits()) - 1;
        let mut last = params
            .getContext()
            .wrapping_add((history & mask) << params.getQualityContextLocation());
        if params.isDoPos() {
            let position = at(
                params.getPositionContextTable().ok_or_else(null)?,
                state.getBases().min(1023),
            )?;
            last = last.wrapping_add(position << params.getPositionContextLocation());
        }
        if params.isDoDelta() {
            let delta = at(
                params.getDeltaContextTable().ok_or_else(null)?,
                state.getDelta().min(255),
            )?;
            last = last.wrapping_add(delta << params.getDeltaContextLocation());
            state.setDelta(
                state
                    .getDelta()
                    .wrapping_add(i32::from(state.getPreviousQuality() != quality)),
            );
            state.setPreviousQuality(quality);
        }
        if params.isDoSel() {
            last = last.wrapping_add(state.getSelector() << params.getSelectorContextLocation());
        }
        state.setBases(state.getBases().wrapping_sub(1));
        Ok(last & 0xffff)
    }

    pub fn reverseQualities(output: &mut [u8], length: i32, state: &FQZState) -> io::Result<()> {
        let mut start = 0i32;
        let mut record = 0;
        while start < length && record != state.getReadOrdinal() {
            let reverse = at(state.getReverseArray(), record)?;
            let n = at(state.getQualityLengthArray(), record)?;
            if reverse {
                let mut lo = 0;
                let mut hi = n.wrapping_sub(1);
                while lo < hi {
                    let left = start.wrapping_add(lo) as usize;
                    let right = start.wrapping_add(hi) as usize;
                    if left >= output.len() || right >= output.len() {
                        return Err(bounds());
                    }
                    output.swap(left, right);
                    lo += 1;
                    hi -= 1;
                }
            }
            start = start.wrapping_add(n);
            record += 1;
        }
        Ok(())
    }
}
fn at<T: Copy>(array: &[T], index: i32) -> io::Result<T> {
    array
        .get(index as usize)
        .copied()
        .ok_or_else(|| FQZUtils::bounds(index, array.len()))
}
fn bounds() -> io::Error {
    thrown::index(ErrorKind::InvalidData)
}
fn null() -> io::Error {
    let text = "Cannot invoke \"htsjdk.samtools.cram.compression.range.ByteModel.modelDecode(java.nio.ByteBuffer, htsjdk.samtools.cram.compression.range.RangeCoder)\" because the return value of \"htsjdk.samtools.cram.compression.fqzcomp.FQZModels.getSelector()\" is null";
    thrown::null_pointer(ErrorKind::InvalidInput, text)
}
