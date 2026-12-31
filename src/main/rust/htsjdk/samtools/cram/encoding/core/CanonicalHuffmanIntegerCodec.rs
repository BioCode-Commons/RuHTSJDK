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

//! Canonical Huffman integer symbols on a core bit stream.
#![allow(non_snake_case)]
use super::super::CRAMCodec;
use super::{
    huffmanUtils::{HuffmanCanoncialCodeGenerator as Generator, HuffmanParams},
    CoreCodec,
};
use crate::htsjdk::samtools::cram::io::{BitInputStream, BitOutputStream};
use std::io::{self, ErrorKind};

pub struct CanonicalHuffmanIntegerCodec<'a> {
    core: CoreCodec<'a>,
    helper: Generator<i32>,
}
impl<'a> CanonicalHuffmanIntegerCodec<'a> {
    pub(crate) fn read_from(&self, input: &mut dyn BitInputStream) -> io::Result<i32> {
        self.helper.read(input)
    }

    pub fn new(
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
        params: &HuffmanParams<i32>,
    ) -> io::Result<Self> {
        Self::newNullable(input, output, Some(params))
    }
    pub fn newNullable(
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
        params: Option<&HuffmanParams<i32>>,
    ) -> io::Result<Self> {
        Ok(Self {
            core: CoreCodec::new(input, output),
            helper: Generator::newNullable(params)
                .map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?,
        })
    }
}
impl CRAMCodec<i32> for CanonicalHuffmanIntegerCodec<'_> {
    fn read(&mut self) -> io::Result<i32> {
        // The generator consults its alphabet before fetching any bits.
        if self.helper.getCanonicalCodeWords().is_empty() {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "Unable to map huffman code from input stream to a valid symbol",
            ));
        }
        let input=self.core.input("readBits(int)").map_err(|_|io::Error::new(
            ErrorKind::InvalidInput,
            "Cannot invoke \"htsjdk.samtools.cram.io.BitInputStream.readBits(int)\" because \"bitInputStream\" is null"
        ))?;
        self.helper.read(input)
    }
    fn write(&mut self, value: i32) -> io::Result<()> {
        let output=self.core.output("write(int, int)").map_err(|_|{
            // Unknown symbols are rejected even with no stream configured.
            if self.helper.getCodeWordLenForValue(value).is_err(){
                io::Error::new(ErrorKind::InvalidInput,format!("Attempt to write a symbol ({value}) that is not in the symbol alphabet for this huffman encoder (found code word null)."))
            }else{
                io::Error::new(ErrorKind::InvalidInput,"Cannot invoke \"htsjdk.samtools.cram.io.BitOutputStream.write(int, int)\" because \"bitOutputStream\" is null")
            }
        })?;
        self.helper.write(output, value)?;
        Ok(())
    }
    fn readLength(&mut self, _length: i32) -> io::Result<i32> {
        Err(io::Error::new(
            ErrorKind::Unsupported,
            "read(length) only applicable array codecs",
        ))
    }
}
