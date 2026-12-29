//! CRAM rANS state and frequency primitives. Frequencies and shifts use
//! Java's signed wrapping integer operations.
#![allow(non_snake_case)]
use super::Constants;
use crate::htsjdk::samtools::cram::thrown;
use java_behavior::math;
use std::io::{self, ErrorKind};

const SYMBOLS: usize = Constants::NUMBER_OF_SYMBOLS as usize;
fn at(index: i32, size: usize) -> io::Error {
    thrown::array_index(
        ErrorKind::InvalidInput,
        format!("Index {index} out of bounds for length {size}"),
    )
}
fn next(bytes: &[u8], position: &mut i32) -> io::Result<i64> {
    let index = *position;
    *position = index.wrapping_add(1);
    bytes
        .get(index as usize)
        .map(|b| i64::from(*b))
        .ok_or_else(|| at(index, bytes.len()))
}
fn total(freq: &[i32]) -> i32 {
    freq.iter().copied().fold(0, i32::wrapping_add)
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Utils;

impl Utils {
    pub const fn new() -> Self {
        Self
    }

    pub const fn RANSGetCumulativeFrequency(r: i64, scale_bits: i32) -> i32 {
        r as i32 & 1i32.wrapping_shl(scale_bits as u32).wrapping_sub(1)
    }
    /// Nx16 commits the position only after reading both little-endian bytes.
    pub fn RANSDecodeRenormalizeNx16(mut r: i64, buf: &[u8], pos: &mut i32) -> io::Result<i64> {
        if r < i64::from(Constants::RANS_Nx16_LOWER_BOUND) {
            let mut index = *pos;
            r = (r << 16) | next(buf, &mut index)? | (next(buf, &mut index)? << 8);
            *pos = index;
        }
        Ok(r)
    }
    /// 4x8 advances the caller's cursor as it attempts each read.
    pub fn RANSDecodeRenormalize4x8(mut r: i64, buf: &[u8], pos: &mut i32) -> io::Result<i64> {
        while r < i64::from(Constants::RANS_4x8_LOWER_BOUND) {
            r = (r << 8) | next(buf, pos)?;
        }
        Ok(r)
    }

    pub fn normaliseFrequenciesOrder0(freq: &mut [i32], bits: i32) -> io::Result<()> {
        let sum = total(freq);
        let target = 1i32.wrapping_shl(bits as u32);
        if freq.len() < SYMBOLS {
            return Err(at(freq.len() as i32, freq.len()));
        }
        let freq = &mut freq[..SYMBOLS];
        let mut largest = 0;
        let mut maximum = 0;
        for (index, &v) in freq.iter().enumerate() {
            if v > maximum {
                largest = index;
                maximum = v;
            }
        }
        let scale = if sum > 0 {
            ((i64::from(target) << 31) / i64::from(sum)) + i64::from((1 << 30) / sum)
        } else {
            0
        };
        let mut scaled = 0i32;
        for value in freq.iter_mut().filter(|v| **v != 0) {
            *value = (i64::from(*value).wrapping_mul(scale) >> 31) as i32;
            if *value == 0 {
                *value = 1;
            }
            scaled = scaled.wrapping_add(*value);
        }
        freq[largest] = freq[largest].wrapping_add(target.wrapping_sub(scaled));
        Ok(())
    }
    pub fn normaliseFrequenciesOrder1<T: AsRef<[i32]> + AsMut<[i32]>>(
        freq: &mut [T],
        shift: i32,
    ) -> io::Result<()> {
        Self::contexts(freq, |row, count| {
            let bits =
                ((math::log(f64::from(count)) / std::f64::consts::LN_2).ceil() as i32).min(shift);
            Self::normaliseFrequenciesOrder0(row, if bits == 0 { 1 } else { bits })
        })
    }
    pub fn normaliseFrequenciesOrder0Shift(freq: &mut [i32], bits: i32) -> io::Result<()> {
        let mut sum = total(freq);
        let target = 1i32.wrapping_shl(bits as u32);
        if sum == 0 || sum == target {
            return Ok(());
        }
        let mut shift = 0;
        while sum < target {
            sum = sum.wrapping_mul(2);
            shift += 1;
            if sum == 0 && target > 0 {
                // Invalid signed totals would otherwise double zero forever.
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "Frequency total cannot reach target",
                ));
            }
        }
        for i in 0..SYMBOLS {
            let size = freq.len();
            let value = freq.get_mut(i).ok_or_else(|| at(i as i32, size))?;
            *value = value.wrapping_shl(shift);
        }
        Ok(())
    }
    pub fn normaliseFrequenciesOrder1Shift<T: AsRef<[i32]> + AsMut<[i32]>>(
        freq: &mut [T],
        shift: i32,
    ) -> io::Result<()> {
        Self::contexts(freq, |row, _| {
            Self::normaliseFrequenciesOrder0Shift(row, shift)
        })
    }
    fn contexts<T: AsRef<[i32]> + AsMut<[i32]>>(
        freq: &mut [T],
        mut f: impl FnMut(&mut [i32], i32) -> io::Result<()>,
    ) -> io::Result<()> {
        if freq.len() <= SYMBOLS {
            return Err(at(SYMBOLS as i32, freq.len()));
        }
        let (rows, counts) = freq.split_at_mut(SYMBOLS);
        let counts = counts[0].as_ref();
        for (index, row) in rows.iter_mut().enumerate() {
            let n = *counts
                .get(index)
                .ok_or_else(|| at(index as i32, counts.len()))?;
            if n != 0 {
                f(row.as_mut(), n)?;
            }
        }
        Ok(())
    }
}
