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

//! Beta integer encoding parameters in ITF8 form.
#![allow(non_snake_case)]
use super::super::CRAMEncoding;
use super::BetaIntegerCodec;
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::cram::{
    io::{BitInputStream, BitOutputStream, ITF8},
    structure::EncodingID,
};
use std::{fmt, io};

#[derive(Clone, Copy, Debug)]
pub struct BetaIntegerEncoding {
    offset: i32,
    bits: i32,
}
impl BetaIntegerEncoding {
    pub fn new(offset: i32, bits: i32) -> io::Result<Self> {
        if bits < 0 {
            return Err(thrown::argument(
                io::ErrorKind::InvalidInput,
                "Number of bits per value must not be negative",
            ));
        }
        if bits > 32 {
            return Err(thrown::argument(
                io::ErrorKind::InvalidInput,
                "Number of bits per value must be 32 or lower",
            ));
        }
        Ok(Self { offset, bits })
    }
    pub fn fromSerializedEncodingParams(mut data: &[u8]) -> io::Result<Self> {
        let offset = ITF8::readUnsignedITF8Buffer(&mut data)?;
        let bits = ITF8::readUnsignedITF8Buffer(&mut data)?;
        Self::new(offset, bits)
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl CRAMEncoding<i32> for BetaIntegerEncoding {
    type ReadStreams<'a> = &'a mut dyn BitInputStream;
    type WriteStreams<'a> = &'a mut dyn BitOutputStream;
    type Codec<'a> = BetaIntegerCodec<'a>;
    fn id(&self) -> EncodingID {
        EncodingID::BETA
    }
    fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
        let mut data = Vec::with_capacity(ITF8::MAX_BYTES as usize * 2);
        ITF8::writeUnsignedITF8(self.offset, &mut data)?;
        ITF8::writeUnsignedITF8(self.bits, &mut data)?;
        Ok(data)
    }
    fn buildCodec<'a>(
        &self,
        input: Option<Self::ReadStreams<'a>>,
        output: Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        Ok(BetaIntegerCodec::new(input, output, self.offset, self.bits))
    }
}
impl fmt::Display for BetaIntegerEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Offset: {} BitsPerValue: {}", self.offset, self.bits)
    }
}
