//! CRAM 3.1 adaptive arithmetic decoding. STRIPE children share one input
//! cursor. EXT calls the external compressor factory for BZIP2 support.
#![allow(non_snake_case)]
use super::super::{CompressionUtils as U, ExternalCompressor};
use super::{ByteModel, Constants, RangeCoder, RangeOrder, RangeParams as Params};
use crate::htsjdk::samtools::{
    cram::{structure::block::BlockCompressionMethod as Method, thrown, CRAMException},
    util::heap_limit,
};
use std::io::{self, ErrorKind};

#[derive(Clone, Copy, Debug, Default)]
pub struct RangeDecode;
impl RangeDecode {
    pub const fn new() -> Self {
        Self
    }

    pub fn uncompress(&self, mut input: &[u8]) -> io::Result<Vec<u8>> {
        self.uncompressBuffer(&mut input)
    }

    /// Advance the remaining input slice as bytes are read, including on error.
    /// A standalone NOSZ stream has an implied size of zero.
    pub fn uncompressBuffer(&self, input: &mut &[u8]) -> io::Result<Vec<u8>> {
        Self::decode_stream::<false>(input)
    }

    // See EQH-CRAM-AHEAD. A stripe can override its parent's implied
    // length. Charge all children and parents before decoding them.
    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn predict(mut input: &[u8]) -> io::Result<Vec<u8>> {
        Self::decode_stream::<true>(&mut input)
    }

    fn decode_stream<const AHEAD: bool>(input: &mut &[u8]) -> io::Result<Vec<u8>> {
        let mut left = 4 * 1024 * 1024usize;
        let mut stack = Vec::<Stripe>::new();
        let mut size = 0;
        loop {
            let mut data = if input.is_empty() {
                Vec::new()
            } else {
                let params = Params::new(i32::from(byte(input)?));
                if !params.isNosz() {
                    size = U::readUint7(input)?;
                }
                if AHEAD {
                    if stack.len() > 4 || size as usize > 2 * 1024 * 1024 {
                        return Err(ErrorKind::Unsupported.into());
                    }
                    left = left
                        .checked_sub(size as usize)
                        .ok_or(ErrorKind::Unsupported)?;
                }
                if params.isStripe() {
                    let count = usize::from(byte(input)?);
                    // The Java decoder reads the compressed lengths but does
                    // not use them to limit the input for individual children.
                    for _ in 0..count {
                        U::readUint7(input)?;
                    }
                    if count > 0 {
                        let frame = Stripe {
                            size,
                            count,
                            children: Vec::new(),
                        };
                        size = frame.length(0);
                        stack.push(frame);
                        continue;
                    }
                    U::allocateByteBuffer(size)?
                } else {
                    decode::<AHEAD>(input, params, size)?
                }
            };
            loop {
                let Some(parent) = stack.last_mut() else {
                    return Ok(data);
                };
                parent.children.push(data);
                if parent.children.len() < parent.count {
                    size = parent.length(parent.children.len());
                    break;
                }
                data = parent.transpose()?;
                stack.pop();
            }
        }
    }
}

fn byte(input: &mut &[u8]) -> io::Result<u8> {
    let (&b, rest) = input
        .split_first()
        .ok_or_else(|| thrown::underflow(ErrorKind::UnexpectedEof))?;
    *input = rest;
    Ok(b)
}

fn bounds() -> io::Error {
    thrown::index(ErrorKind::InvalidData)
}

struct Stripe {
    size: i32,
    count: usize,
    children: Vec<Vec<u8>>,
}
impl Stripe {
    fn length(&self, index: usize) -> i32 {
        let n = self.count as i32;
        self.size.div_euclid(n) + i32::from(self.size % n > index as i32)
    }
    fn transpose(&self) -> io::Result<Vec<u8>> {
        if self.size >= 0
            && self
                .children
                .iter()
                .enumerate()
                .any(|(i, data)| data.len() < self.length(i) as usize)
        {
            return Err(bounds());
        }
        let mut out = U::allocateByteBuffer(self.size)?;
        for (i, value) in out.iter_mut().enumerate() {
            *value = self.children[i % self.count][i / self.count];
        }
        Ok(out)
    }
}

fn decode<const AHEAD: bool>(
    input: &mut &[u8],
    params: Params,
    length: i32,
) -> io::Result<Vec<u8>> {
    let mut mapping = Vec::new();
    let size = if params.isPack() {
        let count = byte(input)?;
        if !(1..=16).contains(&count) {
            return Err(io::Error::new(ErrorKind::InvalidData, CRAMException::withMessage(
                format!("Bit Packing is not permitted when number of distinct symbols is greater than 16 or equal to 0. Number of distinct symbols: {count}")
            )));
        }
        for _ in 0..count {
            mapping.push(byte(input)?);
        }
        U::readUint7(input)?
    } else {
        length
    };
    if AHEAD && size as usize > 2 * 1024 * 1024 {
        return Err(ErrorKind::Unsupported.into());
    }
    let data = if params.isCAT() {
        if size < 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("newLimit < 0: ({size} < 0)"),
            ));
        }
        if size as usize > input.len() {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("newLimit > capacity: ({size} > {})", input.len()),
            ));
        }
        let (payload, rest) = input.split_at(size as usize);
        *input = rest;
        payload.to_vec()
    } else if params.isExternalCompression() {
        let payload = std::mem::take(input);
        if AHEAD {
            super::super::BZIP2ExternalCompressor::predict(payload, size as usize)?
        } else {
            let compressor = <dyn ExternalCompressor>::getCompressorForMethod(
                Method::BZIP2,
                <dyn ExternalCompressor>::NO_COMPRESSION_ARG,
            )?;
            compressor.uncompress(payload)?.into_owned()
        }
    } else {
        arithmetic(input, params, size)?
    };
    if mapping.is_empty() {
        return Ok(data);
    }
    // ByteBuffer.get(index) and array access have different bounds
    // diagnostics. Process all available packed symbols before a missing byte.
    let per_byte = match mapping.len() {
        1 => return U::decodePack(&data, &mapping, 1, length),
        2 => 8,
        3..=4 => 4,
        _ => 2,
    };
    let available = data.len().saturating_mul(per_byte).min(i32::MAX as usize) as i32;
    let unpacked = U::decodePack(&data, &mapping, mapping.len() as i32, length.min(available))?;
    if length > available {
        return Err(bounds());
    }
    Ok(unpacked)
}

fn arithmetic(input: &mut &[u8], params: Params, size: i32) -> io::Result<Vec<u8>> {
    let size = usize::try_from(size).map_err(|_| {
        thrown::argument(
            ErrorKind::InvalidInput,
            format!("capacity < 0: ({size} < 0)"),
        )
    })?;
    heap_limit::check(size)?;
    let symbols = match byte(input)? {
        0 => Constants::NUMBER_OF_SYMBOLS,
        n => i32::from(n),
    };
    let order_one = params.getOrder() == RangeOrder::ONE;
    let mut literals = vec![ByteModel::new(symbols)?; if order_one { symbols as usize } else { 1 }];
    let mut runs = if params.isRLE() {
        vec![ByteModel::new(4)?; 258]
    } else {
        Vec::new()
    };
    let mut coder = RangeCoder::new();
    coder.rangeDecodeStart(input)?;
    // Grow as symbols are decoded instead of preallocating an untrusted length.
    let mut out = Vec::with_capacity(size.min(65536));
    let mut last = 0;
    while out.len() < size {
        let symbol = literals[last].modelDecode(input, &mut coder)? as u8;
        out.push(symbol);
        if order_one {
            last = symbol as usize;
        }
        if !runs.is_empty() {
            let mut context = symbol as usize;
            let mut run = 0;
            loop {
                let part = runs[context].modelDecode(input, &mut coder)? as usize;
                run += part;
                if part < 3 {
                    break;
                }
                context = if context < 256 { 256 } else { 257 };
            }
            if run > size - out.len() {
                return Err(bounds());
            }
            out.resize(out.len() + run, symbol);
        }
    }
    Ok(out)
}
