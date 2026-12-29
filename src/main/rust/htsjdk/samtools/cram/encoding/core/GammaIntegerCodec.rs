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

//! Elias gamma encoding of offset-adjusted positive Java integers.
#![allow(non_snake_case)]
use super::super::CRAMCodec;
use super::CoreCodec;
use crate::htsjdk::samtools::cram::io::{BitInputStream, BitOutputStream};
use crate::htsjdk::samtools::cram::thrown;
use java_behavior::math;
use std::io::{self, ErrorKind};

pub struct GammaIntegerCodec<'a> {
    core: CoreCodec<'a>,
    offset: i32,
}
impl<'a> GammaIntegerCodec<'a> {
    pub fn new(
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
        offset: i32,
    ) -> Self {
        Self {
            core: CoreCodec::new(input, output),
            offset,
        }
    }
}
impl CRAMCodec<i32> for GammaIntegerCodec<'_> {
    fn read(&mut self) -> io::Result<i32> {
        let input = self.core.input("readBit()")?;
        let mut zeros = 0i32;
        while !input.readBit()? {
            zeros = zeros.wrapping_add(1);
        }
        let value = input.readBits(zeros)? | 1i32.wrapping_shl(zeros as u32);
        Ok(value.wrapping_sub(self.offset))
    }
    fn write(&mut self, value: i32) -> io::Result<()> {
        let n = value.wrapping_add(self.offset);
        if n < 1 {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!(
                    "Gamma codec handles only positive values.  Value {value} + Offset {} <= 0",
                    self.offset
                ),
            ));
        }
        let length = 1 + (math::log(f64::from(n)) / std::f64::consts::LN_2) as i32;
        let out = self.core.output("write(long, int)")?;
        if length > 1 {
            out.writeLongBits(0, length - 1)?;
        }
        out.writeLongBits(i64::from(n), length)
    }
}
