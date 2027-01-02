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

//! External array payload descriptor. Supply the byte streams selected
//! by the content ID when constructing the codec.
#![allow(non_snake_case)]
use super::super::{CRAMEncoding, EncodingStream};
use super::{ExternalByteArrayCodec, ExternalEncoding};
use crate::htsjdk::samtools::cram::{
    io::{CRAMByteReader, CRAMByteWriter, ITF8},
    structure::EncodingID,
};
use std::{fmt, io};

#[derive(Clone, Copy, Debug)]
pub struct ExternalByteArrayEncoding {
    external: ExternalEncoding,
}
impl ExternalByteArrayEncoding {
    pub const fn new(content_id: i32) -> Self {
        Self {
            external: ExternalEncoding::new(content_id),
        }
    }
    pub(crate) const fn getExternalBlockContentId(&self) -> i32 {
        self.external.getExternalBlockContentId()
    }
    pub fn fromSerializedEncodingParams(data: &[u8]) -> io::Result<Self> {
        Ok(Self::new(ITF8::readUnsignedITF8Bytes(data)?))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl CRAMEncoding<Vec<u8>> for ExternalByteArrayEncoding {
    type ReadStreams<'a> = &'a mut CRAMByteReader;
    type WriteStreams<'a> = &'a mut CRAMByteWriter;
    type Codec<'a> = ExternalByteArrayCodec<'a>;
    fn stream(&self) -> EncodingStream {
        EncodingStream::External(self.getExternalBlockContentId())
    }
    fn id(&self) -> EncodingID {
        self.external.id()
    }
    fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
        Ok(self.external.toSerializedEncodingParams())
    }
    fn buildCodec<'a>(
        &self,
        input: Option<Self::ReadStreams<'a>>,
        output: Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        Ok(ExternalByteArrayCodec::new(input, output))
    }
}
impl fmt::Display for ExternalByteArrayEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.external.fmt(f)
    }
}
