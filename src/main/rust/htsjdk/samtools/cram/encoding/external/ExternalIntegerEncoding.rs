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

//! External integer encoding. Provide the streams selected by the external block content ID.
#![allow(non_snake_case)]
use super::super::{CRAMEncoding, EncodingStream};
use super::{ExternalEncoding, ExternalIntegerCodec};
use crate::htsjdk::samtools::cram::{
    io::{CRAMByteReader, CRAMByteWriter, ITF8},
    structure::EncodingID,
};
use std::{fmt, io};

#[derive(Clone, Copy, Debug)]
pub struct ExternalIntegerEncoding {
    external: ExternalEncoding,
}
impl ExternalIntegerEncoding {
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
impl CRAMEncoding<i32> for ExternalIntegerEncoding {
    type ReadStreams<'a> = &'a mut CRAMByteReader;
    type WriteStreams<'a> = &'a mut CRAMByteWriter;
    type Codec<'a> = ExternalIntegerCodec<'a>;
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
        Ok(ExternalIntegerCodec::new(input, output))
    }
}
impl fmt::Display for ExternalIntegerEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.external.fmt(f)
    }
}
