//! CRAM 3.1 adaptive arithmetic encoding with the range codec's block framing.
//! EXT delegates to the external BZIP2 compressor when one is available.
#![allow(non_snake_case)]
use super::super::{CompressionUtils as U, ExternalCompressor};
use super::{ByteModel, Constants, RangeCoder, RangeOrder, RangeParams as Params};
use crate::htsjdk::samtools::cram::structure::block::BlockCompressionMethod as Method;
use std::io::{self, ErrorKind};

#[derive(Clone, Copy, Debug, Default)]
pub struct RangeEncode;

impl RangeEncode {
    pub const fn new() -> Self {
        Self
    }

    pub fn compress(&self, input: &[u8], params: Params) -> io::Result<Vec<u8>> {
        self.compressBuffer(input, &mut 0, params)
    }

    /// The input spans index zero through the Java buffer's limit.
    /// Arithmetic coding and packing use absolute indices starting at zero.
    /// STRIPE and the unpacked CAT and EXT paths consume the active region.
    pub(crate) fn compressBuffer(
        &self,
        input: &[u8],
        position: &mut usize,
        params: Params,
    ) -> io::Result<Vec<u8>> {
        let active = input.get(*position..).ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidInput,
                format!("newPosition > limit: ({} > {})", *position, input.len()),
            )
        })?;
        if active.is_empty() {
            return Ok(Vec::new());
        }
        let size = i32::try_from(active.len()).map_err(|_| {
            io::Error::new(ErrorKind::InvalidInput, "Input exceeds Java buffer length")
        })?;
        let mut output = U::allocateOutputBuffer(size)?;
        let mut header = vec![params.getFormatFlags() as u8];
        if !params.isNosz() {
            U::writeUint7(size, &mut header)?;
        }
        if params.isStripe() {
            let sizes = U::buildStripeUncompressedSizes(size);
            let mut streams = U::stripeTranspose(active, &sizes)?;
            header.push(U::getStripeNumStreams() as u8);
            for stream in &mut streams {
                *stream = self.compress(stream, Params::new(Params::NOSZ_FLAG_MASK))?;
                U::writeUint7(stream.len() as i32, &mut header)?;
            }
            for stream in streams {
                append(&mut header, &stream, output.len())?;
            }
            *position = input.len();
            return Ok(header);
        }
        let indexed = &input[..active.len()];
        let packed = if params.isPack() {
            pack(indexed, &mut header)?
        } else {
            None
        };
        if params.isCAT() || params.isExternalCompression() {
            let payload = packed.as_deref().unwrap_or(active);
            if params.isCAT() {
                append(&mut header, payload, output.len())?;
            } else {
                if packed.is_none() {
                    *position = input.len();
                }
                let compressor = <dyn ExternalCompressor>::getCompressorForMethod(
                    Method::BZIP2,
                    <dyn ExternalCompressor>::NO_COMPRESSION_ARG,
                )?;
                append(
                    &mut header,
                    &compressor.compress(payload, None)?,
                    output.len(),
                )?;
            }
            if packed.is_none() {
                *position = input.len();
            }
            return Ok(header);
        }
        let data = packed.as_deref().unwrap_or(indexed);
        let symbols = i32::from(data.iter().copied().max().unwrap_or_default()) + 1;
        // An alphabet of 256 symbols is written as zero.
        header.push(symbols as u8);
        output[..header.len()].copy_from_slice(&header);
        let mut coder = RangeCoder::new();
        coder.setOutput(&mut output, header.len() as i32);
        encode(data, params, symbols, &mut coder)?;
        coder.rangeEncodeEnd()?;
        let end = coder.getOutputPosition() as usize;
        output.truncate(end);
        Ok(output)
    }
}

fn append(out: &mut Vec<u8>, data: &[u8], capacity: usize) -> io::Result<()> {
    if data.len() > capacity.saturating_sub(out.len()) {
        return Err(io::Error::new(
            ErrorKind::WriteZero,
            "BufferOverflowException",
        ));
    }
    out.extend_from_slice(data);
    Ok(())
}

fn pack(data: &[u8], header: &mut Vec<u8>) -> io::Result<Option<Vec<u8>>> {
    let mut frequencies = [0; Constants::NUMBER_OF_SYMBOLS as usize];
    for &symbol in data {
        frequencies[symbol as usize] += 1;
    }
    let mut mapping = [0; Constants::NUMBER_OF_SYMBOLS as usize];
    let mut count = 0;
    for (i, &freq) in frequencies.iter().enumerate() {
        if freq > 0 {
            mapping[i] = count;
            count += 1;
        }
    }
    // A one-symbol alphabet has a mapping and no packed payload bytes.
    if (1..=16).contains(&count) {
        U::encodePack(data, header, &frequencies, &mapping, count).map(Some)
    } else {
        header[0] &= !(Params::PACK_FLAG_MASK as u8);
        Ok(None)
    }
}

fn encode(data: &[u8], params: Params, symbols: i32, coder: &mut RangeCoder<'_>) -> io::Result<()> {
    let order_one = params.getOrder() == RangeOrder::ONE;
    let mut literals = vec![ByteModel::new(symbols)?; if order_one { symbols as usize } else { 1 }];
    let mut runs = if params.isRLE() {
        vec![ByteModel::new(4)?; 258]
    } else {
        Vec::new()
    };
    let mut last = 0;
    let mut i = 0;
    while i < data.len() {
        let symbol = data[i];
        literals[last].modelEncode(coder, i32::from(symbol))?;
        if order_one {
            last = symbol as usize;
        }
        i += 1;
        if !runs.is_empty() {
            let start = i;
            while i < data.len() && data[i] == symbol {
                i += 1;
            }
            let mut repeat = i - start;
            // The first digit is conditioned on the literal. Continuation
            // digits use context 256 once, then 257 through the final digit.
            let mut context = symbol as usize;
            loop {
                let part = repeat.min(3);
                runs[context].modelEncode(coder, part as i32)?;
                if part < 3 {
                    break;
                }
                repeat -= part;
                context = if context < 256 { 256 } else { 257 };
            }
        }
    }
    Ok(())
}
