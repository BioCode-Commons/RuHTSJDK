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

//! ITF8 integer alphabets and lengths for canonical Huffman coding.
#![allow(non_snake_case)]
use super::super::CRAMEncoding;
use super::{huffmanUtils::HuffmanParams, CanonicalHuffmanIntegerCodec};
use crate::htsjdk::samtools::cram::{
    io::{BitInputStream, BitOutputStream, ITF8},
    structure::EncodingID,
};
use std::{
    fmt,
    io::{self, ErrorKind},
};

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct CanonicalHuffmanIntegerEncoding {
    params: HuffmanParams<i32>,
}
impl CanonicalHuffmanIntegerEncoding {
    pub fn new(symbols: impl AsRef<[i32]>, lengths: impl AsRef<[i32]>) -> Self {
        Self {
            params: HuffmanParams::new(symbols.as_ref(), lengths.as_ref()),
        }
    }
    pub fn fromSerializedEncodingParams(mut data: &[u8]) -> io::Result<Self> {
        let symbols = Self::read_list(&mut data)?;
        let lengths = Self::read_list(&mut data)?;
        Ok(Self {
            params: HuffmanParams::new(symbols, lengths),
        })
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into().is_some_and(|value| value == self)
    }
    pub fn hashCode(&self) -> i32 {
        self.params.hashCode()
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }

    // Both byte and integer Huffman headers use ITF8 counts and lengths.
    // Each element needs at least one byte. Check this lower bound before
    // allocating memory for an untrusted count.
    pub(super) fn count(data: &mut &[u8]) -> io::Result<usize> {
        let n = ITF8::readUnsignedITF8Buffer(data)?;
        if n < 0 {
            return Err(io::Error::new(ErrorKind::InvalidInput, n.to_string()));
        }
        if n as usize > data.len() {
            return Err(io::Error::new(
                ErrorKind::UnexpectedEof,
                "BufferUnderflowException",
            ));
        }
        Ok(n as usize)
    }
    pub(super) fn read_list(data: &mut &[u8]) -> io::Result<Vec<i32>> {
        let n = Self::count(data)?;
        (0..n).map(|_| ITF8::readUnsignedITF8Buffer(data)).collect()
    }
    pub(super) fn write_list(out: &mut Vec<u8>, items: &[i32]) -> io::Result<()> {
        ITF8::writeUnsignedITF8(items.len() as i32, out)?;
        for &value in items {
            ITF8::writeUnsignedITF8(value, out)?;
        }
        Ok(())
    }
    pub(super) fn finish(mut out: Vec<u8>, symbols: usize, lengths: &[i32]) -> io::Result<Vec<u8>> {
        // Java reserves space per element only. This can overflow on empty
        // or malformed parameters even though both count fields are required.
        let capacity =
            ITF8::MAX_BYTES.wrapping_mul((symbols as i32).wrapping_add(lengths.len() as i32));
        if capacity < 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("capacity < 0: ({capacity} < 0)"),
            ));
        }
        Self::write_list(&mut out, lengths)?;
        if out.len() > capacity as usize {
            return Err(io::Error::new(
                ErrorKind::WriteZero,
                "BufferOverflowException",
            ));
        }
        Ok(out)
    }
}
impl CRAMEncoding<i32> for CanonicalHuffmanIntegerEncoding {
    type ReadStreams<'a> = &'a mut dyn BitInputStream;
    type WriteStreams<'a> = &'a mut dyn BitOutputStream;
    type Codec<'a> = CanonicalHuffmanIntegerCodec<'a>;
    fn id(&self) -> EncodingID {
        EncodingID::HUFFMAN
    }
    fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
        let symbols = self.params.getSymbols();
        let mut bytes = Vec::new();
        Self::write_list(&mut bytes, symbols)?;
        Self::finish(bytes, symbols.len(), self.params.getCodeWordLengths())
    }
    fn buildCodec<'a>(
        &self,
        input: Option<Self::ReadStreams<'a>>,
        output: Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        CanonicalHuffmanIntegerCodec::new(input, output, &self.params)
    }
}
impl fmt::Display for CanonicalHuffmanIntegerEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.params.fmt(f)
    }
}
