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
 * distributed under the License inputStream distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! A signed stop byte followed by the ITF8 identifier of its external block.
#![allow(non_snake_case)]
use super::super::{CRAMEncoding, EncodingStream};
use super::{ByteArrayStopCodec, ExternalEncoding};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::cram::{
    io::{CRAMByteReader, CRAMByteWriter, ITF8},
    structure::EncodingID,
};
use std::{fmt, io};

#[derive(Clone, Copy, Debug)]
pub struct ByteArrayStopEncoding {
    stop: i8,
    external: ExternalEncoding,
}
impl ByteArrayStopEncoding {
    pub const fn new(stop: i8, content_id: i32) -> Self {
        Self {
            stop,
            external: ExternalEncoding::new(content_id),
        }
    }
    pub const fn getExternalBlockContentId(&self) -> i32 {
        self.external.getExternalBlockContentId()
    }
    pub fn fromSerializedEncodingParams(data: &[u8]) -> io::Result<Self> {
        let (&stop, data) = data
            .split_first()
            .ok_or_else(|| thrown::underflow(io::ErrorKind::UnexpectedEof))?;
        Ok(Self::new(stop as i8, ITF8::readUnsignedITF8Bytes(data)?))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl CRAMEncoding<Vec<u8>> for ByteArrayStopEncoding {
    type ReadStreams<'a> = &'a mut CRAMByteReader;
    type WriteStreams<'a> = &'a mut CRAMByteWriter;
    type Codec<'a> = ByteArrayStopCodec<'a>;
    fn stream(&self) -> EncodingStream {
        EncodingStream::External(self.getExternalBlockContentId())
    }
    fn id(&self) -> EncodingID {
        EncodingID::BYTE_ARRAY_STOP
    }
    fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
        let mut params = Vec::with_capacity(1 + ITF8::MAX_BYTES as usize);
        params.push(self.stop as u8);
        ITF8::writeUnsignedITF8(self.getExternalBlockContentId(), &mut params)?;
        Ok(params)
    }
    fn buildCodec<'a>(
        &self,
        input: Option<Self::ReadStreams<'a>>,
        output: Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        Ok(ByteArrayStopCodec::new(input, output, self.stop))
    }
}
impl fmt::Display for ByteArrayStopEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} StopByte: {}", self.external, self.stop)
    }
}
