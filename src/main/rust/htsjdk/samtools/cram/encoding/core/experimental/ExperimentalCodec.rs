//! Bit streams and shared quotient/remainder operations for the legacy
//! Golomb codecs. The Rice variant writes each unary bit individually.
use super::{super::CoreCodec, ExperimentalEncoding};
use crate::htsjdk::samtools::cram::io::{BitInputStream, BitOutputStream};
use crate::htsjdk::samtools::cram::thrown;
use java_behavior::math;
use std::io;

pub struct ExperimentalCodec<'a> {
    pub(super) core: CoreCodec<'a>,
}
impl<'a> ExperimentalCodec<'a> {
    pub(super) fn new(
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
        subclass: &str,
    ) -> Self {
        ExperimentalEncoding::warn("ExperimentalCodec", "codec", subclass);
        Self {
            core: CoreCodec::new(input, output),
        }
    }
    pub(super) fn golomb(
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
        subclass: &str,
        m: i32,
    ) -> io::Result<Self> {
        let streams = Self::new(input, output, subclass);
        if m < 2 {
            return Err(thrown::argument(
                io::ErrorKind::InvalidInput,
                "M parameter must be at least 2.",
            ));
        }
        Ok(streams)
    }
    // The reference uses floor(log2(m)) + 1 even at powers of two.
    fn layout(m: i32) -> (i32, i64) {
        let bits = (math::log(f64::from(m)) / std::f64::consts::LN_2 + 1.0) as i32;
        (bits, (1i64 << bits) - i64::from(m))
    }
    pub(super) fn read_golomb(&mut self, m: i32) -> io::Result<i64> {
        let input = self.core.input("readBit()")?;
        let mut quotient = 0i64;
        while input.readBit()? {
            quotient = quotient.wrapping_add(1);
        }
        let (bits, cutoff) = Self::layout(m);
        let mut rem = i64::from(input.readBits(bits - 1)?);
        if rem >= cutoff {
            rem = ((rem << 1) | i64::from(input.readBits(1)?)) - cutoff;
        }
        Ok(quotient.wrapping_mul(i64::from(m)).wrapping_add(rem))
    }
    pub(super) fn write_golomb(&mut self, value: i64, m: i32, wide: bool) -> io::Result<()> {
        let (bits, cutoff) = Self::layout(m);
        let quotient = value / i64::from(m);
        let rem = value % i64::from(m);
        let output = self.core.output("write(boolean, long)")?;
        output.writeRepeatedBit(true, quotient)?;
        output.writeBit(false)?;
        if rem >= cutoff {
            output.writeBits((rem + cutoff) as i32, bits)
        } else if wide {
            output.writeLongBits(rem, bits - 1)
        } else {
            output.writeBits(rem as i32, bits - 1)
        }
    }
}
