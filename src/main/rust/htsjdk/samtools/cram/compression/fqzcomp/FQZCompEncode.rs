//! FQZComp version 5 encoder for concatenated quality bytes.
//! The arithmetic models start afresh for each compressed block.
#![allow(non_snake_case)]
use super::super::{
    range::{ByteModel, Constants, RangeCoder},
    CompressionUtils,
};
use super::FQZUtils;
use crate::htsjdk::samtools::cram::thrown;
use java_behavior::math;
use std::io::{self, ErrorKind, Write};

const REVERSE: i32 = 0x10;
const DEDUP: u8 = 0x02;
const FIXED_LENGTH: u8 = 0x04;
const QUALITY_MAP: u8 = 0x10;
const POSITION_TABLE: u8 = 0x20;
const DELTA_TABLE: u8 = 0x40;
const POSITION_SHIFT: i32 = 10;
const DELTA_SHIFT: i32 = 14;

// Equivalence: EQH-CRAM-QUALITY
// An entire block has the same alphabet. Select the representation
// once so the indexed context table holds just one pointer per slot.
#[derive(Default)]
enum QualityModel {
    #[default]
    Empty,
    Indexed(Vec<Option<Box<IndexedModel>>>),
    Ordinary(Vec<Option<ByteModel>>),
}

impl QualityModel {
    fn new(symbols: i32) -> Self {
        if (16..64).contains(&symbols) {
            Self::Indexed(vec![None; 1 << 16])
        } else {
            Self::Ordinary(vec![None; 1 << 16])
        }
    }

    fn reset(&mut self, symbols: i32) {
        match self {
            Self::Empty => unreachable!(),
            Self::Indexed(models) => {
                for model in models.iter_mut().flatten() {
                    **model = IndexedModel::new(symbols);
                }
            }
            Self::Ordinary(models) => {
                for model in models.iter_mut().flatten() {
                    model.reset();
                }
            }
        }
    }
}

// Equivalence: EQH-CRAM-QUALITY
#[derive(Clone)]
struct IndexedModel {
    // suffix[i] includes rank i. The unused entries, including the
    // sentinel after the last rank, are zero.
    suffix: [u16; 64],
    rank: [u8; 64],
    symbol: [u8; 64],
}

impl IndexedModel {
    fn new(symbols: i32) -> Self {
        let order = std::array::from_fn(|i| i as u8);
        Self {
            suffix: std::array::from_fn(|i| (symbols - i as i32).max(0) as u16),
            rank: order,
            symbol: order,
        }
    }

    #[inline]
    fn modelEncode(&mut self, coder: &mut RangeCoder<'_>, q: usize) -> io::Result<()> {
        let i = self.rank[q] as usize;
        let a = &mut self.suffix;
        let total = a[0];
        coder.encodeQuality(total - a[i], a[i] - a[i + 1], total)?;

        // A window starting at 15 - min(i, 15) contains exactly
        // min(i + 1, 16) steps followed by zeros. Update the first
        // sixteen suffixes together, then the remainder through i.
        const STEP: u16 = Constants::STEP as u16;
        const ADD: [u16; 32] = {
            let mut steps = [0; 32];
            let mut j = 0;
            while j < 16 {
                steps[j] = STEP;
                j += 1;
            }
            steps
        };
        let offset = 15usize.saturating_sub(i);
        for j in 0..16 {
            a[j] += ADD[offset + j];
        }
        if i >= 16 {
            for value in &mut a[16..=i] {
                *value += STEP;
            }
        }
        if a[0] > Constants::MAX_FREQ as u16 {
            Self::modelRenormalize(a);
        }
        if i > 0 {
            let freq = a[i] - a[i + 1];
            let before = a[i - 1] - a[i];
            if freq > before {
                // Only the suffix starting between the two ranks changes.
                a[i] -= freq - before;
                let previous = self.symbol[i - 1] as usize;
                self.symbol.swap(i, i - 1);
                self.rank.swap(q, previous);
            }
        }
        Ok(())
    }

    fn modelRenormalize(suffix: &mut [u16; 64]) {
        let mut old = 0;
        let mut sum = 0;
        for value in suffix.iter_mut().rev() {
            let freq = *value - old;
            old = *value;
            sum += freq - (freq >> 1);
            *value = sum;
        }
    }
}

#[derive(Default)]
pub struct FQZCompEncode {
    buffer: Vec<u8>,
    quality: QualityModel,
    symbols: i32,
}

impl FQZCompEncode {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn compress(&mut self, data: &[u8], lengths: &[i32]) -> io::Result<Vec<u8>> {
        self.compressWithFlags(data, lengths, None)
    }

    pub fn compressWithFlags(
        &mut self,
        mut data: &[u8],
        lengths: &[i32],
        flags: Option<&[i32]>,
    ) -> io::Result<Vec<u8>> {
        self.compressBuffer(&mut data, lengths, flags)
    }

    /// The input slice advances when Java copies the active buffer into
    /// its workspace, after the parameter scan and before range encoding.
    pub fn compressBuffer(
        &mut self,
        data: &mut &[u8],
        lengths: &[i32],
        flags: Option<&[i32]>,
    ) -> io::Result<Vec<u8>> {
        if data.is_empty() {
            return Ok(Vec::new());
        }
        let size = i32::try_from(data.len()).map_err(|_| {
            io::Error::new(ErrorKind::InvalidInput, "Input exceeds Java buffer length")
        })?;
        let params = Params::build(data, lengths, flags.is_some())?;
        let capacity = size.wrapping_add((lengths.len() as i32).wrapping_mul(5));
        let capacity = ((f64::from(capacity) * 1.1) as i32).wrapping_add(10000);
        let mut out = CompressionUtils::allocateByteBuffer(capacity)?;
        let mut destination = out.as_mut_slice();
        CompressionUtils::writeUint7(size, &mut destination)?;
        params.write(&mut destination)?;
        let header = capacity - destination.len() as i32;
        if self.buffer.len() < data.len() {
            self.buffer.resize(data.len(), 0);
        }
        self.buffer[..data.len()].copy_from_slice(std::mem::take(data));
        if let Some(flags) = flags {
            reverse(&mut self.buffer, lengths, flags)?;
        }
        // The context space is 16 bits wide. Only allocate a model the
        // first time its context occurs, then reset it on subsequent calls.
        let symbols = params.max_symbol + 1;
        if self.symbols != symbols {
            self.quality = QualityModel::new(symbols);
            self.symbols = symbols;
        } else {
            self.quality.reset(symbols);
        }
        let mut coder = RangeCoder::new();
        coder.setOutput(&mut out, header);
        // Keep the whole workspace visible to malformed lengths in
        // matches_previous. The main loop still stops at the active size.
        let data = &self.buffer;
        match &mut self.quality {
            QualityModel::Empty => unreachable!(),
            QualityModel::Indexed(models) => Self::encode(
                data,
                size,
                &mut coder,
                &params,
                lengths,
                flags,
                |coder, last, q| {
                    let model =
                        models[last].get_or_insert_with(|| Box::new(IndexedModel::new(symbols)));
                    model.modelEncode(coder, q as usize)
                },
            ),
            QualityModel::Ordinary(models) => Self::encode(
                data,
                size,
                &mut coder,
                &params,
                lengths,
                flags,
                |coder, last, q| {
                    let model = &mut models[last];
                    if model.is_none() {
                        *model = Some(ByteModel::new(symbols)?);
                    }
                    model
                        .as_mut()
                        .expect("model initialized")
                        .modelEncode(coder, q)
                },
            ),
        }?;
        coder.rangeEncodeEnd()?;
        let written = coder.getOutputPosition() as usize;
        if let Some(flags) = flags {
            reverse(&mut self.buffer, lengths, flags)?;
        }
        out.truncate(written);
        Ok(out)
    }

    // Equivalence: EQH-CRAM-QUALITY
    fn encode(
        data: &[u8],
        size: i32,
        coder: &mut RangeCoder<'_>,
        params: &Params,
        lengths: &[i32],
        flags: Option<&[i32]>,
        mut encode_quality: impl FnMut(&mut RangeCoder<'_>, usize, i32) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut length_models = vec![ByteModel::new(256)?; 4];
        let mut reverse_model = ByteModel::new(2)?;
        let mut duplicate_model = ByteModel::new(2)?;
        let mask = (1 << params.qbits) - 1;
        let mut record = 0;
        let mut previous_len = 0;
        let mut remaining = 0i32;
        let mut last = 0usize;
        let mut history = 0i32;
        let mut changes = 0usize;
        let mut previous = 0;
        let mut i = 0i32;
        while i < size {
            if remaining == 0 {
                let len = get(lengths, record)?;
                if params.flags & FIXED_LENGTH == 0 || record == 0 {
                    for (model, byte) in length_models.iter_mut().zip(len.to_le_bytes()) {
                        model.modelEncode(coder, i32::from(byte))?;
                    }
                }
                if let Some(flags) = flags {
                    let reverse = get(flags, record)? & REVERSE != 0;
                    reverse_model.modelEncode(coder, i32::from(reverse))?;
                }
                record += 1;
                if params.flags & DEDUP != 0 {
                    let duplicate = i > 0 && len == previous_len && matches_previous(data, i, len)?;
                    duplicate_model.modelEncode(coder, i32::from(duplicate))?;
                    if duplicate {
                        i = i.wrapping_add(len);
                        continue;
                    }
                }
                previous_len = len;
                remaining = len;
                last = 0;
                history = 0;
                changes = 0;
                previous = 0;
            }
            let raw = get(data, i)?;
            let q = params.map[raw as usize];
            // A malformed reversal length can pull a byte into the
            // active prefix from the preceding block's larger workspace.
            // The ordinary search fails at the same index in every order.
            if q > params.max_symbol {
                return ByteModel::new(params.max_symbol + 1)?.modelEncode(coder, q);
            }
            encode_quality(coder, last, q)?;
            history = (history << params.qshift).wrapping_add(q);
            let position = get(&params.position, remaining.min(1023))? << POSITION_SHIFT;
            let delta = params.delta[changes.min(255)] << DELTA_SHIFT;
            last = (((history & mask) + position + delta) & 0xffff) as usize;
            changes += usize::from(previous != q);
            previous = q;
            remaining = remaining.wrapping_sub(1);
            i += 1;
        }
        Ok(())
    }

    /// Serialize the increasing table values as runs of lengths, followed
    /// by a second run-length coding of repeated length bytes.
    pub fn storeArray(out: &mut (impl Write + ?Sized), array: &[i32], size: i32) -> io::Result<()> {
        let mut tmp = [0u8; 4096];
        let mut used = 0;
        let mut i = 0;
        let mut value = 0;
        while i < size {
            let start = i;
            while i < size && get(array, i)? == value {
                i += 1;
            }
            let mut length = i - start;
            loop {
                let part = length.min(255);
                *tmp.get_mut(used)
                    .ok_or_else(|| FQZUtils::bounds(used as i32, 4096))? = part as u8;
                used += 1;
                length -= part;
                if part != 255 {
                    break;
                }
            }
            value += 1;
        }
        let mut last = None;
        let mut index = 0;
        while index < used {
            let byte = tmp[index];
            out.write_all(&[byte]).map_err(overflow)?;
            index += 1;
            if Some(byte) == last {
                let begin = index;
                while index < used && tmp[index] == byte {
                    index += 1;
                }
                out.write_all(&[(index - begin) as u8]).map_err(overflow)?;
            } else {
                last = Some(byte);
            }
        }
        Ok(())
    }
}

fn overflow(e: io::Error) -> io::Error {
    if e.kind() == ErrorKind::WriteZero {
        thrown::overflow(ErrorKind::WriteZero)
    } else {
        e
    }
}

fn get<T: Copy>(data: &[T], index: i32) -> io::Result<T> {
    data.get(index as usize)
        .copied()
        .ok_or_else(|| FQZUtils::bounds(index, data.len()))
}

fn matches_previous(data: &[u8], offset: i32, length: i32) -> io::Result<bool> {
    let prev = offset.wrapping_sub(length);
    for i in 0..length {
        if get(data, prev.wrapping_add(i))? != get(data, offset.wrapping_add(i))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn reverse(data: &mut [u8], lengths: &[i32], flags: &[i32]) -> io::Result<()> {
    let mut start = 0i32;
    for (index, &length) in lengths.iter().enumerate() {
        let end = start.wrapping_add(length);
        if get(flags, index as i32)? & REVERSE != 0 {
            let mut lo = start;
            let mut hi = end.wrapping_sub(1);
            while lo < hi {
                if lo as usize >= data.len() {
                    return Err(FQZUtils::bounds(lo, data.len()));
                }
                if hi as usize >= data.len() {
                    return Err(FQZUtils::bounds(hi, data.len()));
                }
                data.swap(lo as usize, hi as usize);
                lo += 1;
                hi -= 1;
            }
        }
        start = end;
    }
    Ok(())
}
struct Params {
    flags: u8,
    reverse: bool,
    qbits: i32,
    qshift: i32,
    max_symbol: i32,
    map: [i32; 256],
    inverse: Vec<u8>,
    position: [i32; 1024],
    delta: [i32; 256],
}
impl Params {
    fn build(data: &[u8], lengths: &[i32], reverse: bool) -> io::Result<Self> {
        let mut present = [false; 256];
        let mut max_symbol = 0;
        for &value in data {
            present[value as usize] = true;
            max_symbol = max_symbol.max(i32::from(value));
        }
        let count = present.iter().filter(|&&x| x).count() as i32;
        let small = data.len() < 5_000_000;
        let (mut qbits, qshift) = match count {
            ..=4 => (10, 2),
            5..=8 => (if small { 6 } else { 9 }, 3),
            _ => (10, 5),
        };
        if data.len() < 300_000 {
            qbits = qshift;
        }
        let (pbits, pshift) = if count <= 4 && small {
            (2, 5)
        } else {
            let first = f64::from(lengths.first().copied().unwrap_or(0));
            let shift = (math::log(first / 16.0) / std::f64::consts::LN_2 + 0.5) as i32;
            (4, shift.max(0))
        };

        let mut flags = POSITION_TABLE | DELTA_TABLE;
        let mut inverse = Vec::new();
        let mut map = [0; 256];
        if count <= 8 && count * 2 < max_symbol {
            flags |= QUALITY_MAP;
            for (i, &found) in present.iter().enumerate() {
                if found {
                    map[i] = inverse.len() as i32;
                    inverse.push(i as u8);
                }
            }
            max_symbol = count;
        } else {
            map = std::array::from_fn(|i| i as i32);
        }
        if lengths.windows(2).all(|pair| pair[0] == pair[1]) {
            flags |= FIXED_LENGTH;
        }
        if reverse {
            let mut previous = 0;
            let mut offset = 0i32;
            let mut duplicates = 0;
            // Count matching adjacent records before any reversals.
            for (index, &length) in lengths.iter().enumerate() {
                if index > 0
                    && length == previous
                    && offset >= length
                    && matches_previous(data, offset, length)?
                {
                    duplicates += 1;
                }
                previous = length;
                offset = offset.wrapping_add(length);
            }
            if (lengths.len() + 1) / (duplicates + 1) < 500 {
                flags |= DEDUP;
            }
        }
        let position = std::array::from_fn(|i| ((i as i32) >> pshift).min((1 << pbits) - 1));
        // The square-root lookup saturates at three for the two delta bits.
        let delta = std::array::from_fn(|i| match i >> 1 {
            0 => 0,
            1..=3 => 1,
            4..=8 => 2,
            _ => 3,
        });
        Ok(Self {
            flags,
            reverse,
            qbits,
            qshift,
            max_symbol,
            map,
            inverse,
            position,
            delta,
        })
    }

    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        // One parameter block, zero initial context and quality location.
        out.write_all(&[
            5,
            if self.reverse { 4 } else { 0 },
            0,
            0,
            self.flags,
            self.max_symbol as u8,
            ((self.qbits << 4) | self.qshift) as u8,
            14,
            ((POSITION_SHIFT << 4) | DELTA_SHIFT) as u8,
        ])
        .map_err(overflow)?;
        out.write_all(&self.inverse).map_err(overflow)?;
        FQZCompEncode::storeArray(out, &self.position, 1024)?;
        FQZCompEncode::storeArray(out, &self.delta, 256)
    }
}
