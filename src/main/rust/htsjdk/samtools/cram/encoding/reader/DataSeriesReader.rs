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

//! Read one CRAM data series using the encoding chosen by its descriptor.
//! Clone the stream set when constructing several series for one slice.
//! Clones refer to the same bit and byte cursors.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::cram::{
    encoding::{CRAMEncoding, EncodingFactory, FactoryCodec, FactoryReadStreams, FactoryValue},
    structure::{DataSeriesType, EncodingDescriptor},
};
use std::io;

pub struct DataSeriesReader<'a> {
    codec: FactoryCodec<'a>,
}
impl<'a> DataSeriesReader<'a> {
    pub fn new<T: AsRef<[u8]>>(
        value_type: DataSeriesType,
        descriptor: &EncodingDescriptor<T>,
        streams: impl Into<Option<FactoryReadStreams<'a>>>,
    ) -> io::Result<Self> {
        let encoding = EncodingFactory::createCRAMEncoding(value_type, descriptor)?;
        let codec = encoding.buildCodec(streams.into(), None)?;
        Ok(Self { codec })
    }
    pub fn readData(&mut self) -> io::Result<FactoryValue> {
        self.codec.read()
    }
    // Equivalence: EQH-CRAM-SERIES
    /// `readData`. A byte array can use the storage of `spare`.
    pub(super) fn readDataReusing(&mut self, spare: Vec<u8>) -> io::Result<FactoryValue> {
        self.codec.read_reusing(None, spare)
    }

    /// Pass the requested length to the codec, including zero or invalid
    /// lengths. Some codecs reject this overload without consuming data.
    pub fn readDataArray(&mut self, length: i32) -> io::Result<FactoryValue> {
        self.codec.readLength(length)
    }
}
