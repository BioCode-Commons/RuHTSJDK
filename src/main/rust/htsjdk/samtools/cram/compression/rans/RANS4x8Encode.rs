//! CRAM 3.0 rANS with four interleaved states and byte renormalization.
#![allow(non_snake_case)]
use super::rans_encode::{Counts, EncodingTables};
use super::{Constants as C, RANS4x8Params, RANSEncode, RANSOrder, Utils};
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind};

const PREFIX: usize = C::RANS_4x8_PREFIX_BYTE_LENGTH as usize;
const SIZE: usize = C::NUMBER_OF_SYMBOLS as usize;

#[derive(Default)]
pub struct RANS4x8Encode {
    tables: EncodingTables,
}

impl RANS4x8Encode {
    pub fn new() -> Self {
        Self::default()
    }

    /// Order one divides the byte stream into four nonempty substreams.
    /// Shorter inputs are encoded with order zero even if order one was requested.
    pub fn compress(&mut self, input: &[u8], params: RANS4x8Params) -> io::Result<Vec<u8>> {
        if input.is_empty() {
            return Ok(Vec::new());
        }
        let len = i32::try_from(input.len()).map_err(|_| {
            io::Error::new(ErrorKind::InvalidInput, "Input exceeds Java array length")
        })?;
        let maximum = len.wrapping_add(len / 4).wrapping_add(64);
        if maximum < 0 {
            return Err(thrown::negative_size(
                ErrorKind::InvalidInput,
                maximum.to_string(),
            ));
        }
        let order = if len < 4 {
            RANSOrder::ZERO
        } else {
            params.getOrder()
        };
        let mut out = vec![0; PREFIX];
        match order {
            RANSOrder::ZERO => {
                let mut freq = [0; SIZE];
                for &c in input {
                    freq[c as usize] += 1;
                }
                Utils::normaliseFrequenciesOrder0(&mut freq, C::TOTAL_FREQ_SHIFT)?;
                self.tables.buildSymsOrder0(&freq);
                write_row(&mut out, &freq);
            }
            RANSOrder::ONE => {
                let (freq, contexts) = order_one_counts(input);
                self.tables.buildSymsOrder1(&freq);
                write_runs(&mut out, &contexts, |out, i| write_row(out, &freq[i]));
            }
        }

        let symbols = self.tables.getEncodingSymbols();
        let mut payload = vec![0; maximum as usize];
        let mut pos = maximum;
        let mut states = [i64::from(C::RANS_4x8_LOWER_BOUND); 4];
        match order {
            RANSOrder::ZERO => {
                let row = &symbols[0];
                for (i, &c) in input.iter().enumerate().rev() {
                    let state = &mut states[i % 4];
                    *state = row[c as usize].putSymbol4x8(*state, &mut payload, &mut pos)?;
                }
            }
            RANSOrder::ONE => {
                let quarter = input.len() / 4;
                // The final substream includes all excess bytes.
                for i in (4 * quarter..input.len()).rev() {
                    let symbol = &symbols[input[i - 1] as usize][input[i] as usize];
                    states[3] = symbol.putSymbol4x8(states[3], &mut payload, &mut pos)?;
                }
                for offset in (0..quarter).rev() {
                    for (lane, state) in states.iter_mut().enumerate().rev() {
                        let i = lane * quarter + offset;
                        let context = if offset == 0 {
                            0
                        } else {
                            input[i - 1] as usize
                        };
                        let symbol = &symbols[context][input[i] as usize];
                        *state = symbol.putSymbol4x8(*state, &mut payload, &mut pos)?;
                    }
                }
            }
        }
        // The backwards writer places the four final states before the payload.
        if pos < 16 {
            return Err(thrown::array_index(
                ErrorKind::WriteZero,
                format!("Index -1 out of bounds for length {maximum}"),
            ));
        }
        for state in states {
            out.extend_from_slice(&(state as i32).to_le_bytes());
        }
        out.extend_from_slice(&payload[pos as usize..]);
        let compressed = (out.len() - PREFIX) as i32;
        out[0] = order.ordinal() as u8;
        out[1..5].copy_from_slice(&compressed.to_le_bytes());
        out[5..PREFIX].copy_from_slice(&len.to_le_bytes());
        Ok(out)
    }
}
impl RANSEncode<RANS4x8Params> for RANS4x8Encode {
    fn compress(&mut self, input: &[u8], params: RANS4x8Params) -> io::Result<Vec<u8>> {
        self.compress(input, params)
    }
}

fn order_one_counts(input: &[u8]) -> (Vec<Counts>, Counts) {
    let mut freq = vec![[0; SIZE]; SIZE];
    let mut contexts = [0; SIZE];
    let mut previous = 0;
    for &c in input {
        freq[previous][c as usize] += 1;
        contexts[previous] += 1;
        previous = c as usize;
    }
    // Retain transitions across the three boundaries, then count each
    // additional substream's first symbol in context zero as well.
    let quarter = input.len() / 4;
    for lane in 1..4 {
        freq[0][input[lane * quarter] as usize] += 1;
    }
    contexts[0] += 3;
    for (row, &count) in freq.iter_mut().zip(&contexts) {
        if count == 0 {
            continue;
        }
        let scale = f64::from(C::TOTAL_FREQ) / f64::from(count);
        let (mut largest, mut maximum, mut sum) = (0, 0, 0);
        for (index, n) in row.iter_mut().enumerate() {
            if *n == 0 {
                continue;
            }
            if *n > maximum {
                largest = index;
                maximum = *n;
            }
            *n = ((f64::from(*n) * scale) as i32).max(1);
            sum += *n;
        }
        row[largest] += C::TOTAL_FREQ - sum;
    }
    (freq, contexts)
}

// Both context indices and symbol indices use the same run-length scheme.
// The second consecutive index is explicit and carries the number following it.
fn write_runs(out: &mut Vec<u8>, counts: &Counts, mut emit: impl FnMut(&mut Vec<u8>, usize)) {
    let mut remaining = 0;
    for (i, &n) in counts.iter().enumerate() {
        if n == 0 {
            continue;
        }
        if remaining > 0 {
            remaining -= 1;
        } else {
            out.push(i as u8);
            if i != 0 && counts[i - 1] != 0 {
                remaining = counts[i + 1..]
                    .iter()
                    .take_while(|&&value| value != 0)
                    .count();
                out.push(remaining as u8);
            }
        }
        emit(out, i);
    }
    out.push(0);
}

fn write_row(out: &mut Vec<u8>, row: &Counts) {
    write_runs(out, row, |out, index| {
        let n = row[index];
        if n >= 128 {
            out.push((128 | (n >> 8)) as u8);
        }
        out.push(n as u8);
    });
}
