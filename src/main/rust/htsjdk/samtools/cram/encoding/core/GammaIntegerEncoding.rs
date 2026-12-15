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

//! Gamma integer encoding parameters in ITF8 form.
#![allow(non_snake_case)]
use super::super::CRAMEncoding;
use super::GammaIntegerCodec;
use crate::htsjdk::samtools::cram::{
    io::{BitInputStream, BitOutputStream, ITF8},
    structure::EncodingID,
};
use std::{fmt, io};

#[derive(Clone, Copy, Debug)]
pub struct GammaIntegerEncoding {
    offset: i32,
}
impl GammaIntegerEncoding {
    pub const fn new(offset: i32) -> Self {
        Self { offset }
    }
    pub fn fromSerializedEncodingParams(data: &[u8]) -> io::Result<Self> {
        Ok(Self::new(ITF8::readUnsignedITF8Bytes(data)?))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl CRAMEncoding<i32> for GammaIntegerEncoding {
    type ReadStreams<'a> = &'a mut dyn BitInputStream;
    type WriteStreams<'a> = &'a mut dyn BitOutputStream;
    type Codec<'a> = GammaIntegerCodec<'a>;
    fn id(&self) -> EncodingID {
        EncodingID::GAMMA
    }
    fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
        Ok(ITF8::writeUnsignedITF8Bytes(self.offset))
    }
    fn buildCodec<'a>(
        &self,
        input: Option<Self::ReadStreams<'a>>,
        output: Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        Ok(GammaIntegerCodec::new(input, output, self.offset))
    }
}
impl fmt::Display for GammaIntegerEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Offset: {}", self.offset)
    }
}
