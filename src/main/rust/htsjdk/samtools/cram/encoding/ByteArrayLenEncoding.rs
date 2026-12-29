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

//! A composite byte array records a length encoding followed by the payload
//! encoding. Each child can select the core block or an external content ID.
#![allow(non_snake_case)]
use super::{
    ByteArrayLenCodec, CRAMEncoding, EncodingFactory, EncodingStream, FactoryCodec,
    FactoryEncoding, FactoryReadStreams, FactoryWriteStreams,
};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::cram::{
    io::ITF8,
    structure::{DataSeriesType, EncodingID},
};
use std::{fmt, io};

#[derive(Clone, Debug)]
pub struct ByteArrayLenEncoding {
    lengths: Box<FactoryEncoding>,
    bytes: Box<FactoryEncoding>,
}
impl ByteArrayLenEncoding {
    pub fn new(lengths: impl Into<FactoryEncoding>, bytes: impl Into<FactoryEncoding>) -> Self {
        Self {
            lengths: Box::new(lengths.into()),
            bytes: Box::new(bytes.into()),
        }
    }
    pub fn lengthEncoding(&self) -> &FactoryEncoding {
        &self.lengths
    }
    pub fn byteEncoding(&self) -> &FactoryEncoding {
        &self.bytes
    }
    pub(super) fn uses(&self, stream: EncodingStream) -> bool {
        self.lengths.uses(stream) || self.bytes.uses(stream)
    }
    pub fn fromSerializedEncodingParams(data: &[u8]) -> io::Result<Self> {
        Self::parse(data, 0)
    }
    fn parse(mut data: &[u8], depth: usize) -> io::Result<Self> {
        // Rust cannot unwind a stack overflow. Reject pathological recursive
        // descriptors before they can exhaust the stack in the codec builder.
        if depth >= 128 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "StackOverflowError",
            ));
        }
        let lengths = Self::child(&mut data, DataSeriesType::INT, depth)?;
        let bytes = Self::child(&mut data, DataSeriesType::BYTE_ARRAY, depth)?;
        Ok(Self::new(lengths, bytes))
    }
    fn child(data: &mut &[u8], kind: DataSeriesType, depth: usize) -> io::Result<FactoryEncoding> {
        fn underflow() -> io::Error {
            thrown::underflow(io::ErrorKind::UnexpectedEof)
        }
        let (&byte, rest) = data.split_first().ok_or_else(underflow)?;
        *data = rest;
        let index = byte as i8;
        let ids = EncodingID::values();
        let id = *ids.get(index as usize).ok_or_else(|| {
            thrown::array_index(
                io::ErrorKind::InvalidInput,
                format!("Index {index} out of bounds for length {}", ids.len()),
            )
        })?;
        let size = ITF8::readUnsignedITF8Buffer(data)?;
        if size < 0 {
            return Err(thrown::negative_size(
                io::ErrorKind::InvalidInput,
                size.to_string(),
            ));
        }
        // Check the bytes actually present before allocating from the header.
        let params = data.get(..size as usize).ok_or_else(underflow)?;
        *data = &data[size as usize..];
        if id == EncodingID::BYTE_ARRAY_LEN {
            return Self::parse(params, depth + 1).map(FactoryEncoding::ByteArrayLen);
        }
        EncodingFactory::createCRAMEncodingFromParams(kind, id, params)
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl CRAMEncoding<Vec<u8>> for ByteArrayLenEncoding {
    type ReadStreams<'a> = FactoryReadStreams<'a>;
    type WriteStreams<'a> = FactoryWriteStreams<'a>;
    type Codec<'a> = ByteArrayLenCodec<FactoryCodec<'a>, FactoryCodec<'a>>;
    fn id(&self) -> EncodingID {
        EncodingID::BYTE_ARRAY_LEN
    }
    fn stream(&self) -> EncodingStream {
        EncodingStream::Composite
    }
    fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        for encoding in [&self.lengths, &self.bytes] {
            data.push(encoding.id().getId() as u8);
            let params = encoding.toSerializedEncodingParams()?;
            let n = i32::try_from(params.len()).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Input exceeds Java array length",
                )
            })?;
            ITF8::writeUnsignedITF8(n, &mut data)?;
            data.extend_from_slice(&params);
        }
        Ok(data)
    }
    fn buildCodec<'a>(
        &self,
        input: Option<Self::ReadStreams<'a>>,
        output: Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        let (length_in, bytes_in) = input.unwrap_or_default().split(&self.lengths, &self.bytes);
        let (length_out, bytes_out) = output.unwrap_or_default().split(&self.lengths, &self.bytes);
        let lengths = self.lengths.buildCodec(Some(length_in), Some(length_out))?;
        let bytes = self.bytes.buildCodec(Some(bytes_in), Some(bytes_out))?;
        Ok(ByteArrayLenCodec::new(lengths, bytes))
    }
}
impl fmt::Display for ByteArrayLenEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "LenEncoding: {} ByteEncoding: {}",
            self.lengths, self.bytes
        )
    }
}
