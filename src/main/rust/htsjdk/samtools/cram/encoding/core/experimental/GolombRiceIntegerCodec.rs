/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! Legacy Golomb-Rice coding. As in Java, the adjusted integer is widened
//! before an unsigned shift. A negative adjusted value can produce a very
//! large unary prefix. Callers should choose a suitable offset and exponent.
#![allow(non_snake_case)]
use super::ExperimentalCodec;
use crate::htsjdk::samtools::cram::{
    encoding::CRAMCodec,
    io::{BitInputStream, BitOutputStream},
};
use std::io;

pub struct GolombRiceIntegerCodec<'a> {
    streams: ExperimentalCodec<'a>,
    offset: i32,
    log2m: i32,
    m: i32,
    mask: u64,
}
impl<'a> GolombRiceIntegerCodec<'a> {
    pub fn new(
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
        offset: i32,
        log2m: i32,
    ) -> Self {
        let streams = ExperimentalCodec::new(input, output, stringify!(GolombRiceIntegerCodec));
        let m = 1i32.wrapping_shl(log2m as u32);
        let mask = m.wrapping_sub(1) as u64;
        Self {
            streams,
            offset,
            log2m,
            m,
            mask,
        }
    }
    /// The original format string contains the unknown Java conversion %l.
    pub fn toString(&self) -> io::Result<String> {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Conversion = 'l'",
        ))
    }
}
impl CRAMCodec<i32> for GolombRiceIntegerCodec<'_> {
    fn read(&mut self) -> io::Result<i32> {
        let input = self.streams.core.input("readBit()")?;
        let mut unary = 0i32;
        while input.readBit()? {
            unary = unary.wrapping_add(1);
        }
        let rem = input.readBits(self.log2m)?;
        Ok(unary
            .wrapping_mul(self.m)
            .wrapping_add(rem)
            .wrapping_sub(self.offset))
    }
    fn write(&mut self, value: i32) -> io::Result<()> {
        let adjusted = i64::from(value.wrapping_add(self.offset)) as u64;
        let quotient = adjusted.wrapping_shr(self.log2m as u32) as i64;
        let output = self.streams.core.output("write(boolean)")?;
        for _ in 0..quotient {
            output.writeBit(true)?;
        }
        output.writeBit(false)?;
        let remainder = adjusted & self.mask;
        let top = self.log2m.wrapping_sub(1);
        let mut bit = i64::from(1i32.wrapping_shl(top as u32)) as u64;
        for _ in 0..=top {
            output.writeBit(remainder & bit != 0)?;
            bit >>= 1;
        }
        Ok(())
    }
}
