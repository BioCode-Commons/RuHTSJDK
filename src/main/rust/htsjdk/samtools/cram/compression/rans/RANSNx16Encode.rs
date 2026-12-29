//! CRAM 3.1 rANS Nx16 encoding, including the optional byte transforms.
#![allow(non_snake_case)]
use super::super::CompressionUtils as Bytes;
use super::rans_encode::{Counts, EncodingTables};
use super::{Constants as C, RANSEncode, RANSNx16Params as Params, RANSOrder, Utils};
use crate::htsjdk::samtools::cram::thrown;
use std::borrow::Cow;
use std::io::{self, ErrorKind};

const SIZE: usize = C::NUMBER_OF_SYMBOLS as usize;
const SHIFT: i32 = C::TOTAL_FREQ_SHIFT;

#[derive(Default)]
pub struct RANSNx16Encode {
    tables: EncodingTables,
}

impl RANSNx16Encode {
    pub fn new() -> Self {
        Self::default()
    }

    /// A STRIPE header takes precedence over the remaining transforms.
    /// With NOSZ the caller must supply the length through an enclosing stream.
    pub fn compress(&mut self, input: &[u8], params: Params) -> io::Result<Vec<u8>> {
        if input.is_empty() {
            return Ok(Vec::new());
        }
        let size = i32::try_from(input.len()).map_err(|_| {
            io::Error::new(ErrorKind::InvalidInput, "Input exceeds Java array length")
        })?;
        let limit = size.wrapping_add(257 * 257 * 3 + 9);
        if limit < 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("capacity < 0: ({limit} < 0)"),
            ));
        }
        let mut out = vec![params.getFormatFlags() as u8];
        if !params.isNosz() {
            Bytes::writeUint7(size, &mut out)?;
        }
        if params.isStripe() {
            let sizes = Bytes::buildStripeUncompressedSizes(size);
            let mut streams = Bytes::stripeTranspose(input, &sizes)?;
            out.push(Bytes::getStripeNumStreams() as u8);
            for stream in &mut streams {
                *stream = self.compress(stream, Params::new(Params::NOSZ_FLAG_MASK))?;
                Bytes::writeUint7(stream.len() as i32, &mut out)?;
            }
            for stream in streams {
                out.extend_from_slice(&stream);
            }
            check_capacity(out.len(), limit)?;
            return Ok(out);
        }

        let mut data = Cow::Borrowed(input);
        if params.isPack() {
            let freq = counts(input);
            let mut mapping = [0; SIZE];
            let mut n = 0;
            for (i, &f) in freq.iter().enumerate() {
                if f > 0 {
                    mapping[i] = n;
                    n += 1;
                }
            }
            if (2..=16).contains(&n) {
                data = Cow::Owned(Bytes::encodePack(input, &mut out, &freq, &mapping, n)?);
            } else {
                out[0] &= !(Params::PACK_FLAG_MASK as u8);
            }
        }

        let lanes = params.getNumInterleavedRANSStates() as usize;
        if params.isRLE() {
            data = Cow::Owned(self.encode_runs(&data, &mut out, lanes)?);
        }
        if params.isCAT() {
            out.extend_from_slice(&data);
            check_capacity(out.len(), limit)?;
            return Ok(out);
        }
        check_capacity(out.len(), limit)?;
        if data.len() < lanes {
            out[0] &= !(Params::ORDER_FLAG_MASK as u8);
        }
        if !data.is_empty() {
            if out[0] & Params::ORDER_FLAG_MASK as u8 == 0 {
                self.order_zero(&data, lanes, &mut out)?;
            } else {
                self.order_one(&data, lanes, &mut out)?;
            }
        }
        Ok(out)
    }

    /// Raw order zero, also used for RLE metadata and order-one tables.
    fn order_zero(&mut self, input: &[u8], lanes: usize, out: &mut Vec<u8>) -> io::Result<()> {
        let bits = (i32::BITS - (input.len() as i32 - 1).leading_zeros()) as i32;
        let mut freq = counts(input);
        Utils::normaliseFrequenciesOrder0(&mut freq, bits.min(SHIFT))?;
        alphabet(&freq, out);
        for &n in &freq {
            if n == 0 {
                continue;
            }
            if n >= 128 {
                out.push((128 | (n >> 7)) as u8);
            }
            out.push((n & 127) as u8);
        }
        Utils::normaliseFrequenciesOrder0Shift(&mut freq, SHIFT)?;
        self.tables.buildSymsOrder0(&freq);
        self.encode_states(input, lanes, RANSOrder::ZERO, out)
    }

    fn order_one(&mut self, input: &[u8], lanes: usize, out: &mut Vec<u8>) -> io::Result<()> {
        let mut freq = vec![[0; SIZE]; SIZE + 1];
        let mut prev = 0;
        for &c in input {
            freq[SIZE][prev] += 1;
            freq[prev][c as usize] += 1;
            prev = c as usize;
        }
        // The final byte belongs to the alphabet even if it has no successor.
        freq[SIZE][prev] += 1;
        let span = input.len() / lanes;
        for lane in 1..lanes {
            freq[0][input[lane * span] as usize] += 1;
        }
        freq[SIZE][0] += lanes as i32 - 1;
        Utils::normaliseFrequenciesOrder1(&mut freq, SHIFT)?;
        let table = order_one_table(&freq)?;
        let mut packed = Vec::new();
        self.order_zero(&table, 4, &mut packed)?;
        let header = (SHIFT << 4) as u8;
        if packed.len() < table.len() {
            out.push(header | 1);
            Bytes::writeUint7(table.len() as i32, out)?;
            Bytes::writeUint7(packed.len() as i32, out)?;
            out.extend_from_slice(&packed);
        } else {
            out.push(header);
            out.extend_from_slice(&table);
        }
        Utils::normaliseFrequenciesOrder1Shift(&mut freq, SHIFT)?;
        self.tables.buildSymsOrder1(&freq);
        self.encode_states(input, lanes, RANSOrder::ONE, out)
    }

    // Equivalence: EQH-CRAM-NX16
    fn encode_states(
        &self,
        input: &[u8],
        lanes: usize,
        order: RANSOrder,
        out: &mut Vec<u8>,
    ) -> io::Result<()> {
        let size = input.len() as i32;
        let max = size
            .wrapping_add(size / 4)
            .wrapping_add(lanes as i32 * 4 + 64);
        if max < 0 {
            return Err(thrown::negative_size(
                ErrorKind::InvalidInput,
                max.to_string(),
            ));
        }
        let mut payload = vec![0; max as usize];
        let mut pos = max;
        let mut states = [i64::from(C::RANS_Nx16_LOWER_BOUND); 32];
        let states = &mut states[..lanes];
        let symbols = self.tables.getEncodingSymbols();
        match order {
            RANSOrder::ZERO => {
                for (i, &c) in input.iter().enumerate().rev() {
                    // The flags select either 4 or 32 lanes.
                    let state = &mut states[i & (lanes - 1)];
                    *state =
                        symbols[0][c as usize].putSymbolNx16(*state, &mut payload, &mut pos)?;
                }
            }
            RANSOrder::ONE => {
                let span = input.len() / lanes;
                let last = &mut states[lanes - 1];
                for i in (lanes * span..input.len()).rev() {
                    let symbol = &symbols[input[i - 1] as usize][input[i] as usize];
                    *last = symbol.putSymbolNx16(*last, &mut payload, &mut pos)?;
                }
                for offset in (0..span).rev() {
                    for (lane, state) in states.iter_mut().enumerate().rev() {
                        let i = lane * span + offset;
                        let context = if offset == 0 {
                            0
                        } else {
                            input[i - 1] as usize
                        };
                        let symbol = &symbols[context][input[i] as usize];
                        *state = symbol.putSymbolNx16(*state, &mut payload, &mut pos)?;
                    }
                }
            }
        }
        if pos < lanes as i32 * 4 {
            return Err(thrown::array_index(
                ErrorKind::WriteZero,
                format!("Index -1 out of bounds for length {max}"),
            ));
        }
        for &state in states.iter() {
            out.extend_from_slice(&(state as i32).to_le_bytes());
        }
        out.extend_from_slice(&payload[pos as usize..]);
        Ok(())
    }

    fn encode_runs(
        &mut self,
        input: &[u8],
        out: &mut Vec<u8>,
        lanes: usize,
    ) -> io::Result<Vec<u8>> {
        let mut scores = [0; SIZE];
        let mut last = None;
        for &c in input {
            scores[c as usize] += if last == Some(c) { 1 } else { -1 };
            last = Some(c);
        }
        // When no symbol benefits, the reference still records symbol zero.
        if scores.iter().all(|&n| n <= 0) {
            scores[0] = 1;
        }
        let mut meta = vec![0];
        for (i, &n) in scores.iter().enumerate() {
            if n > 0 {
                meta.push(i as u8);
            }
        }
        meta[0] = (meta.len() - 1) as u8;
        let mut encoded = Vec::with_capacity(input.len());
        let mut i = 0;
        while i < input.len() {
            let symbol = input[i];
            encoded.push(symbol);
            i += 1;
            if scores[symbol as usize] > 0 {
                let start = i;
                while i < input.len() && input[i] == symbol {
                    i += 1;
                }
                Bytes::writeUint7((i - start) as i32, &mut meta)?;
            }
        }
        let mut packed = Vec::new();
        self.order_zero(&meta, lanes, &mut packed)?;
        Bytes::writeUint7((meta.len() as i32).wrapping_mul(2), out)?;
        Bytes::writeUint7(encoded.len() as i32, out)?;
        Bytes::writeUint7(packed.len() as i32, out)?;
        out.extend_from_slice(&packed);
        Ok(encoded)
    }
}
impl RANSEncode<Params> for RANSNx16Encode {
    fn compress(&mut self, input: &[u8], params: Params) -> io::Result<Vec<u8>> {
        self.compress(input, params)
    }
}

fn check_capacity(len: usize, limit: i32) -> io::Result<()> {
    if len > limit as usize {
        Err(thrown::overflow(ErrorKind::WriteZero))
    } else {
        Ok(())
    }
}

fn counts(input: &[u8]) -> Counts {
    let mut freq = [0; SIZE];
    for &c in input {
        freq[c as usize] += 1;
    }
    freq
}

fn alphabet(freq: &Counts, out: &mut Vec<u8>) {
    let mut left = 0;
    for (i, &n) in freq.iter().enumerate() {
        if n == 0 {
            continue;
        }
        if left > 0 {
            left -= 1;
            continue;
        }
        out.push(i as u8);
        if i != 0 && freq[i - 1] != 0 {
            left = freq[i + 1..].iter().take_while(|&&f| f != 0).count();
            out.push(left as u8);
        }
    }
    out.push(0);
}

fn order_one_table(freq: &[Counts]) -> io::Result<Vec<u8>> {
    let mut table = Vec::new();
    alphabet(&freq[SIZE], &mut table);
    let symbols: Vec<usize> = freq[SIZE]
        .iter()
        .enumerate()
        .filter_map(|(i, &n)| (n != 0).then_some(i))
        .collect();
    for &context in &symbols {
        let row = &freq[context];
        let mut i = 0;
        while i < symbols.len() {
            let count = row[symbols[i]];
            Bytes::writeUint7(count, &mut table)?;
            i += 1;
            if count == 0 {
                let start = i;
                while i < symbols.len() && row[symbols[i]] == 0 {
                    i += 1;
                }
                table.push((i - start) as u8);
            }
        }
    }
    Ok(table)
}
