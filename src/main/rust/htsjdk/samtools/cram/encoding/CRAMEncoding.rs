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

//! Typed encoding metadata and constructors for codecs borrowing a block
//! stream. The associated stream types let core codecs accept the bit streams
//! directly, without a dependency on a whole slice or container.
#![allow(non_snake_case)]
use super::super::structure::{EncodingDescriptor, EncodingID};
use super::CRAMCodec;
use std::io;

/// The part of a CRAM slice requested by an encoding. A composite
/// encoding supplies its own set of length and value streams.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum EncodingStream {
    Core,
    External(i32),
    Composite,
}

pub trait CRAMEncoding<T> {
    type ReadStreams<'a>;
    type WriteStreams<'a>;
    type Codec<'a>: CRAMCodec<T>;

    fn id(&self) -> EncodingID;
    /// Select the core bit stream unless the encoding names an external ID.
    fn stream(&self) -> EncodingStream {
        EncodingStream::Core
    }
    /// Build from a slice's reader lookup, passing through a missing stream.
    /// The lookup borrows only the selected stream, so independent codecs can
    /// be used concurrently on the same slice.
    fn buildReadCodecFrom<'a>(
        &self,
        select: impl FnOnce(EncodingStream) -> Option<Self::ReadStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        self.buildCodec(select(self.stream()), None)
    }
    /// Select the destination by content ID or by core-stream identity.
    fn buildWriteCodecFrom<'a>(
        &self,
        select: impl FnOnce(EncodingStream) -> Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        self.buildCodec(None, select(self.stream()))
    }
    /// Bind both directions when the caller has input and output slices.
    fn buildCodecFrom<'a>(
        &self,
        input: impl FnOnce(EncodingStream) -> Option<Self::ReadStreams<'a>>,
        output: impl FnOnce(EncodingStream) -> Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>> {
        let stream = self.stream();
        self.buildCodec(input(stream), output(stream))
    }
    fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>>;
    fn toEncodingDescriptor(&self) -> io::Result<EncodingDescriptor> {
        Ok(EncodingDescriptor::new(
            self.id(),
            self.toSerializedEncodingParams()?,
        ))
    }
    fn buildCodec<'a>(
        &self,
        input: Option<Self::ReadStreams<'a>>,
        output: Option<Self::WriteStreams<'a>>,
    ) -> io::Result<Self::Codec<'a>>;
    fn buildReadCodec<'a>(&self, input: Self::ReadStreams<'a>) -> io::Result<Self::Codec<'a>> {
        self.buildCodec(Some(input), None)
    }
    fn buildWriteCodec<'a>(&self, output: Self::WriteStreams<'a>) -> io::Result<Self::Codec<'a>> {
        self.buildCodec(None, Some(output))
    }
}
