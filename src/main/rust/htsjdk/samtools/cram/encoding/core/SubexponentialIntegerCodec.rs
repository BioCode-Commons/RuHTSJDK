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

//! CRAM subexponential integers. A unary prefix selects the suffix length.
#![allow(non_snake_case)]
use super::super::CRAMCodec;
use super::CoreCodec;
use crate::htsjdk::samtools::cram::io::{BitInputStream, BitOutputStream};
use crate::htsjdk::samtools::cram::thrown;
use java_behavior::math;
use std::io::{self, ErrorKind};

pub struct SubexponentialIntegerCodec<'a> {
    core: CoreCodec<'a>,
    offset: i32,
    k: i32,
}
impl<'a> SubexponentialIntegerCodec<'a> {
    pub fn new(
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
        offset: i32,
        k: i32,
    ) -> Self {
        Self {
            core: CoreCodec::new(input, output),
            offset,
            k,
        }
    }
}
impl CRAMCodec<i32> for SubexponentialIntegerCodec<'_> {
    fn read(&mut self) -> io::Result<i32> {
        let input = self.core.input("readBit()")?;
        let mut ones = 0i32;
        while input.readBit()? {
            ones = ones.wrapping_add(1);
        }
        let n = if ones == 0 {
            input.readBits(self.k)?
        } else {
            let bits = ones.wrapping_add(self.k).wrapping_sub(1);
            1i32.wrapping_shl(bits as u32) | input.readBits(bits)?
        };
        Ok(n.wrapping_sub(self.offset))
    }
    fn write(&mut self, value: i32) -> io::Result<()> {
        let n = value.wrapping_add(self.offset);
        if n < 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("Value is less then offset: {value}"),
            ));
        }
        let (bits, ones) = if i64::from(n) < 1i64.wrapping_shl(self.k as u32) {
            (self.k, 0)
        } else {
            let bits = (math::log(f64::from(n)) / std::f64::consts::LN_2) as i32;
            (bits, bits.wrapping_sub(self.k).wrapping_add(1))
        };
        let out = self.core.output("write(boolean, long)")?;
        out.writeRepeatedBit(true, i64::from(ones))?;
        out.writeBit(false)?;
        out.writeLongBits(i64::from(n), bits)
    }
}
