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

//! Byte alphabets are serialized verbatim and ordered as signed Java bytes.
#![allow(non_snake_case)]
use super::super::CRAMEncoding;
use super::{
    huffmanUtils::HuffmanParams, CanonicalHuffmanByteCodec,
    CanonicalHuffmanIntegerEncoding as Header,
};
use crate::htsjdk::samtools::cram::{
    io::{BitInputStream, BitOutputStream, ITF8},
    structure::EncodingID,
};
use std::{fmt, io};

#[derive(Clone, Debug)]
pub struct CanonicalHuffmanByteEncoding {
    params: HuffmanParams<i8>,
}
impl CanonicalHuffmanByteEncoding {
    pub fn new(symbols: impl AsRef<[u8]>, lengths: impl AsRef<[i32]>) -> Self {
        let signed: Vec<i8> = symbols.as_ref().iter().map(|&b| b as i8).collect();
        Self {
            params: HuffmanParams::new(signed, lengths.as_ref()),
        }
    }
    pub fn withSignedSymbols(symbols: impl AsRef<[i8]>, lengths: impl AsRef<[i32]>) -> Self {
        Self {
            params: HuffmanParams::new(symbols.as_ref(), lengths.as_ref()),
        }
    }
    pub fn fromSerializedEncodingParams(mut data: &[u8]) -> io::Result<Self> {
        let count = Header::count(&mut data)?;
        let (symbols, mut tail) = data.split_at(count);
        let symbols: Vec<i8> = symbols.iter().map(|&b| b as i8).collect();
        let lengths = Header::read_list(&mut tail)?;
        Ok(Self {
            params: HuffmanParams::new(symbols, lengths),
        })
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl CRAMEncoding<i8> for CanonicalHuffmanByteEncoding {
    type ReadStreams<'a> = &'a mut dyn BitInputStream;
    type WriteStreams<'a> = &'a mut dyn BitOutputStream;
    type Codec<'a> = CanonicalHuffmanByteCodec<'a>;
    fn id(&self) -> EncodingID {
        EncodingID::HUFFMAN
    }
    fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
        let symbols = self.params.getSymbols();
        let mut bytes = ITF8::writeUnsignedITF8Bytes(symbols.len() as i32);
        bytes.extend(symbols.iter().map(|&b| b as u8));
        Header::finish(bytes, symbols.len(), self.params.getCodeWordLengths())
    }
    fn buildCodec<'a>(
        &self,
        input: Option<Self::ReadStreams<'a>>,
        output: Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        CanonicalHuffmanByteCodec::new(input, output, &self.params)
    }
}
impl fmt::Display for CanonicalHuffmanByteEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.params.fmt(f)
    }
}
