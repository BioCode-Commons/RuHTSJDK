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

//! Fixed-width integer fields with an additive offset. The Java validation
//! uses signed 32-bit addition before comparing with a 64-bit limit.
#![allow(non_snake_case)]
use super::super::CRAMCodec;
use super::CoreCodec;
use crate::htsjdk::samtools::cram::io::{BitInputStream, BitOutputStream};
use std::io::{self, ErrorKind};

pub struct BetaIntegerCodec<'a> {
    core: CoreCodec<'a>,
    offset: i32,
    bits: i32,
    limit: i64,
}
impl<'a> BetaIntegerCodec<'a> {
    /// Width validation belongs to BetaIntegerEncoding. A direct construction
    /// preserves the stream's own handling of out-of-range widths.
    pub fn new(
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
        offset: i32,
        bits: i32,
    ) -> Self {
        Self {
            core: CoreCodec::new(input, output),
            offset,
            bits,
            limit: 1i64.wrapping_shl(bits as u32),
        }
    }
    fn getAndCheckOffsetValue(&self, value: i32) -> io::Result<i32> {
        let n = value.wrapping_add(self.offset);
        if n < 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("Value {value} plus offset {} must be positive", self.offset),
            ));
        }
        if i64::from(n) >= self.limit {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "Value {value} plus offset {} is greater than or equal to limit {}",
                    self.offset, self.limit
                ),
            ));
        }
        Ok(n)
    }
}
impl CRAMCodec<i32> for BetaIntegerCodec<'_> {
    fn read(&mut self) -> io::Result<i32> {
        let n = self.core.input("readBits(int)")?.readBits(self.bits)?;
        Ok(n.wrapping_sub(self.offset))
    }
    fn write(&mut self, value: i32) -> io::Result<()> {
        let n = self.getAndCheckOffsetValue(value)?;
        self.core.output("write(int, int)")?.writeBits(n, self.bits)
    }
}
