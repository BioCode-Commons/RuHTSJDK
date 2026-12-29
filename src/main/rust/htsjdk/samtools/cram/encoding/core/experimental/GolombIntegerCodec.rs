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

//! 32-bit legacy Golomb codec with a unary quotient and a truncated binary remainder.
#![allow(non_snake_case)]
use super::ExperimentalCodec;
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::cram::{
    encoding::CRAMCodec,
    io::{BitInputStream, BitOutputStream},
};
use std::{fmt, io};

pub struct GolombIntegerCodec<'a> {
    streams: ExperimentalCodec<'a>,
    offset: i32,
    m: i32,
}
impl<'a> GolombIntegerCodec<'a> {
    pub fn new(
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
        offset: i32,
        m: i32,
    ) -> io::Result<Self> {
        let streams = ExperimentalCodec::golomb(input, output, stringify!(GolombIntegerCodec), m)?;
        Ok(Self { streams, offset, m })
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl CRAMCodec<i32> for GolombIntegerCodec<'_> {
    fn read(&mut self) -> io::Result<i32> {
        let value = self.streams.read_golomb(self.m)? as i32;
        Ok(value.wrapping_sub(self.offset))
    }
    fn readLength(&mut self, _length: i32) -> io::Result<i32> {
        Err(thrown::runtime(
            io::ErrorKind::Unsupported,
            "Multi-value read method not defined.",
        ))
    }
    fn write(&mut self, value: i32) -> io::Result<()> {
        let adjusted = value.wrapping_add(self.offset);
        self.streams
            .write_golomb(i64::from(adjusted), self.m, false)
    }
}
impl fmt::Display for GolombIntegerCodec<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "m: {}", self.m)
    }
}
