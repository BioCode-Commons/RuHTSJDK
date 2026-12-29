//! Adaptive 32-bit arithmetic coder used by Range and FQZComp. The
//! caller owns the output buffer and the input slice advances as bytes are read.
#![allow(non_snake_case)]
use super::Constants;
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind};

pub struct RangeCoder<'a> {
    low: i64,
    range: i64,
    code: i64,
    pending: i32,
    carry: bool,
    cache: u8,
    out: Option<&'a mut [u8]>,
    position: i32,
}
impl Default for RangeCoder<'_> {
    fn default() -> Self {
        Self::new()
    }
}
fn get(input: &mut &[u8]) -> io::Result<i64> {
    let (&value, rest) = input
        .split_first()
        .ok_or_else(|| thrown::underflow(ErrorKind::UnexpectedEof))?;
    *input = rest;
    Ok(i64::from(value))
}
#[inline]
fn divide(x: i64, y: i64) -> io::Result<i64> {
    if y == 0 {
        Err(thrown::arithmetic(ErrorKind::InvalidData, "/ by zero"))
    } else if let (Ok(a), Ok(b)) = (u32::try_from(x), u32::try_from(y)) {
        // A nonnegative representable quotient is identical at either
        // width. Retain signed Java division on all other inputs.
        Ok(i64::from(a / b))
    } else {
        Ok(x.wrapping_div(y))
    }
}

impl<'a> RangeCoder<'a> {
    pub const fn new() -> Self {
        Self {
            low: 0,
            range: Constants::MAX_RANGE,
            code: 0,
            pending: 0,
            carry: false,
            cache: 0,
            out: None,
            position: 0,
        }
    }
    pub fn setOutput(&mut self, buf: &'a mut [u8], start: i32) {
        self.out = Some(buf);
        self.position = start;
    }
    pub const fn getOutputPosition(&self) -> i32 {
        self.position
    }

    pub fn rangeDecodeStart(&mut self, input: &mut &[u8]) -> io::Result<()> {
        for _ in 0..5 {
            self.code = (self.code << 8).wrapping_add(get(input)?);
        }
        self.code &= Constants::MAX_RANGE;
        Ok(())
    }
    #[inline]
    pub(super) fn rangeGetFrequency(&mut self, total: i32) -> io::Result<i32> {
        self.range = divide(self.range, i64::from(total))?;
        Ok(divide(self.code, self.range)? as i32)
    }
    #[inline]
    pub(super) fn rangeDecode(
        &mut self,
        input: &mut &[u8],
        cumulative: i32,
        frequency: i32,
    ) -> io::Result<()> {
        self.code = self
            .code
            .wrapping_sub(i64::from(cumulative).wrapping_mul(self.range));
        self.range = self.range.wrapping_mul(i64::from(frequency));
        while self.range < 1 << 24 {
            self.range <<= 8;
            self.code = (self.code << 8).wrapping_add(get(input)?);
        }
        Ok(())
    }
    // Equivalence: EQH-CRAM-INTERVAL
    // Only indexed quality models supply these nonempty intervals. Both
    // products fit because neither factor multiplying scale exceeds total.
    #[inline]
    pub(in super::super) fn encodeQuality(
        &mut self,
        cumulative: u16,
        freq: u16,
        total: u16,
    ) -> io::Result<()> {
        let scale = self.range as u32 / u32::from(total);
        let (low, carry) = (self.low as u32).overflowing_add(scale * u32::from(cumulative));
        self.low = i64::from(low);
        self.carry |= carry;
        self.range = i64::from(scale * u32::from(freq));
        while self.range < 1 << 24 {
            self.range <<= 8;
            self.rangeShiftLow()?;
        }
        Ok(())
    }
    pub(super) fn rangeEncode(
        &mut self,
        cumulative: i32,
        frequency: i32,
        total: i32,
    ) -> io::Result<()> {
        let before = self.low;
        self.range = divide(self.range, i64::from(total))?;
        self.low = self
            .low
            .wrapping_add(i64::from(cumulative).wrapping_mul(self.range))
            & Constants::MAX_RANGE;
        self.range = self.range.wrapping_mul(i64::from(frequency));
        if self.low < before {
            self.carry = true;
        }
        while self.range < 1 << 24 {
            self.range <<= 8;
            self.rangeShiftLow()?;
        }
        Ok(())
    }
    pub fn rangeEncodeEnd(&mut self) -> io::Result<()> {
        for _ in 0..5 {
            self.rangeShiftLow()?;
        }
        Ok(())
    }
    fn emit(&mut self, b: u8) -> io::Result<()> {
        // Java post-increments outPos even if the array write fails.
        let i = self.position;
        self.position = self.position.wrapping_add(1);
        let buf = self
            .out
            .as_mut()
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "NullPointerException"))?;
        let size = buf.len();
        let slot = buf.get_mut(i as usize).ok_or_else(|| {
            thrown::array_index(
                ErrorKind::WriteZero,
                format!("Index {i} out of bounds for length {size}"),
            )
        })?;
        *slot = b;
        Ok(())
    }
    fn rangeShiftLow(&mut self) -> io::Result<()> {
        if self.low < 0xff00_0000 || self.carry {
            self.emit(self.cache.wrapping_add(u8::from(self.carry)))?;
            while self.pending > 0 {
                self.emit(if self.carry { 0 } else { 255 })?;
                self.pending -= 1;
            }
            self.cache = (self.low >> 24) as u8;
            self.carry = false;
        } else {
            self.pending = self.pending.wrapping_add(1);
        }
        self.low = (self.low << 8) & Constants::MAX_RANGE;
        Ok(())
    }
}
