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

//! The second ITF8 parameter stores the Rice exponent despite its name m.
#![allow(non_snake_case)]
use super::{ExperimentalEncoding, GolombRiceIntegerCodec};
use crate::htsjdk::samtools::cram::{
    encoding::CRAMEncoding,
    io::{BitInputStream, BitOutputStream},
    structure::EncodingID,
};
use std::{fmt, io};

#[derive(Clone, Copy, Debug)]
pub struct GolombRiceIntegerEncoding {
    params: ExperimentalEncoding,
}
impl GolombRiceIntegerEncoding {
    pub fn new(offset: i32, m: i32) -> Self {
        Self {
            params: ExperimentalEncoding::new(
                EncodingID::GOLOMB_RICE,
                offset,
                m,
                stringify!(GolombRiceIntegerEncoding),
            ),
        }
    }
    pub fn fromSerializedEncodingParams(data: &[u8]) -> io::Result<Self> {
        let (offset, m) = ExperimentalEncoding::parameters(data)?;
        Ok(Self::new(offset, m))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl CRAMEncoding<i32> for GolombRiceIntegerEncoding {
    type ReadStreams<'a> = &'a mut dyn BitInputStream;
    type WriteStreams<'a> = &'a mut dyn BitOutputStream;
    type Codec<'a> = GolombRiceIntegerCodec<'a>;
    fn id(&self) -> EncodingID {
        self.params.id()
    }
    fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
        self.params.toSerializedEncodingParams()
    }
    fn buildCodec<'a>(
        &self,
        input: Option<Self::ReadStreams<'a>>,
        output: Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        Ok(GolombRiceIntegerCodec::new(
            input,
            output,
            self.params.offset,
            self.params.m,
        ))
    }
}
impl fmt::Display for GolombRiceIntegerEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.params.fmt(f)
    }
}
