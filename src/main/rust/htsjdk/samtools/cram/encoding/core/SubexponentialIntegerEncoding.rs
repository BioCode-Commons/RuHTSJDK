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

//! Subexponential integer encoding parameters in ITF8 form.
#![allow(non_snake_case)]
use super::super::CRAMEncoding;
use super::SubexponentialIntegerCodec;
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::cram::{
    io::{BitInputStream, BitOutputStream, ITF8},
    structure::EncodingID,
};
use std::{fmt, io};

#[derive(Clone, Copy, Debug)]
pub struct SubexponentialIntegerEncoding {
    offset: i32,
    k: i32,
}
impl SubexponentialIntegerEncoding {
    pub fn new(offset: i32, k: i32) -> io::Result<Self> {
        if k < 0 {
            return Err(thrown::argument(
                io::ErrorKind::InvalidInput,
                "k parameter must not be negative",
            ));
        }
        Ok(Self { offset, k })
    }
    pub fn fromSerializedEncodingParams(mut data: &[u8]) -> io::Result<Self> {
        let offset = ITF8::readUnsignedITF8Buffer(&mut data)?;
        let k = ITF8::readUnsignedITF8Buffer(&mut data)?;
        Self::new(offset, k)
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl CRAMEncoding<i32> for SubexponentialIntegerEncoding {
    type ReadStreams<'a> = &'a mut dyn BitInputStream;
    type WriteStreams<'a> = &'a mut dyn BitOutputStream;
    type Codec<'a> = SubexponentialIntegerCodec<'a>;
    fn id(&self) -> EncodingID {
        EncodingID::SUBEXPONENTIAL
    }
    fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
        let mut data = Vec::with_capacity(ITF8::MAX_BYTES as usize * 2);
        ITF8::writeUnsignedITF8(self.offset, &mut data)?;
        ITF8::writeUnsignedITF8(self.k, &mut data)?;
        Ok(data)
    }
    fn buildCodec<'a>(
        &self,
        input: Option<Self::ReadStreams<'a>>,
        output: Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        Ok(SubexponentialIntegerCodec::new(
            input,
            output,
            self.offset,
            self.k,
        ))
    }
}
impl fmt::Display for SubexponentialIntegerEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Offset: {} k: {}", self.offset, self.k)
    }
}
