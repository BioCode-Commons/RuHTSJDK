/*
 * Copyright (c) 2007-2010 by The Broad Institute, Inc. and the Massachusetts Institute of Technology.
 * All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL), Version 2.1 which
 * is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR WARRANTIES OF
 * ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING, WITHOUT LIMITATION, WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT
 * OR OTHER DEFECTS, WHETHER OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR
 * RESPECTIVE TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES OF
 * ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES, ECONOMIC
 * DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER THE BROAD OR MIT SHALL
 * BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT SHALL KNOW OF THE POSSIBILITY OF THE
 * FOREGOING.
 */

//! Typed feature decoding. The stream stays in the source so a codec can be
//! reused between inputs without transferring lookahead or position state.
#![allow(non_snake_case)]

use super::{
    index::tabix::TabixFormat, lines_ahead::RecordsAhead, AbstractFeatureCodec, Feature,
    FeatureCodecHeader, TribbleException,
};
use crate::htsjdk::samtools::util::LocationAware;
use std::io::{self, Read};

/// Operations shared by regular and indexable sources. The two source types
/// can have different buffering strategies and accept borrowed readers.
pub trait CodecSource<C: FeatureCodec>: Sized {
    type Input: Read;
    fn fromStream(input: Self::Input) -> io::Result<Self>;
    fn decodeRecord(&mut self, codec: &mut C) -> io::Result<Option<C::Record>>;
    fn decodeLocation(&mut self, codec: &mut C) -> io::Result<Option<C::Record>> {
        AbstractFeatureCodec::<C::Record>::decodeLoc(codec, self)
    }
    fn readSourceHeader(&mut self, codec: &mut C) -> io::Result<FeatureCodecHeader<C::Header>>;
    fn sourceDone(&mut self) -> io::Result<bool>;
    /// Append the next bytes of a source of lines, for a scan that goes on ahead.
    fn readMore(&mut self, _bytes: &mut Vec<u8>) -> io::Result<bool> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn closeSource(&mut self);
    fn defaultTabixFormat() -> Result<TabixFormat, TribbleException> {
        let name = std::any::type_name::<C>()
            .rsplit("::")
            .next()
            .unwrap_or_default();
        Err(TribbleException::new(format!(
            "{name}does not have defined tabix format"
        )))
    }
}

/// A private scan cursor may return a record from bytes in the current
/// buffer, or leave the source untouched for the ordinary decoder.
pub type BufferedScan<C, R> = Box<
    dyn FnMut(&mut C, &mut <C as FeatureCodec>::Source<R>) -> Option<<C as FeatureCodec>::Record>,
>;

pub trait FeatureCodec: Sized {
    type Record: Feature;
    type Header;
    type Source<R: Read>: CodecSource<Self, Input = R>;
    type IndexableSource<R: Read>: CodecSource<Self, Input = R> + LocationAware;

    fn getFeatureType(&self) -> &'static str;
    fn canDecode(&self, path: &str) -> bool;

    fn decodeLoc<S: CodecSource<Self>>(
        &mut self,
        source: &mut S,
    ) -> io::Result<Option<Self::Record>> {
        source.decodeLocation(self)
    }

    fn decode<S: CodecSource<Self>>(&mut self, source: &mut S) -> io::Result<Option<Self::Record>> {
        source.decodeRecord(self)
    }

    /// Whether this codec supports decoding independent batches of lines.
    fn canDecodeAhead(&self) -> bool {
        false
    }

    fn bufferedScan<R: Read>(&self) -> Option<BufferedScan<Self, R>> {
        None
    }

    /// The records of the lines that follow, decoded ahead on the pool. `peeks` tells
    /// that the source reads a line before it returns the one before.
    fn recordsAhead(&self, _peeks: bool) -> Option<Box<dyn RecordsAhead<Self::Record>>> {
        None
    }

    fn readHeader<S: CodecSource<Self>>(
        &mut self,
        source: &mut S,
    ) -> io::Result<FeatureCodecHeader<Self::Header>> {
        source.readSourceHeader(self)
    }

    fn makeSourceFromStream<R: Read>(&self, input: R) -> io::Result<Self::Source<R>> {
        <Self::Source<R> as CodecSource<Self>>::fromStream(input)
    }

    /// Raw byte streams start at zero. For an existing positional or BGZF
    /// stream use the matching adapter in AsciiFeatureCodec or BinaryFeatureCodec.
    fn makeIndexableSourceFromStream<R: Read>(
        &self,
        input: R,
    ) -> io::Result<Self::IndexableSource<R>> {
        <Self::IndexableSource<R> as CodecSource<Self>>::fromStream(input)
    }

    fn isDone<S: CodecSource<Self>>(&self, source: &mut S) -> io::Result<bool> {
        source.sourceDone()
    }

    fn close<S: CodecSource<Self>>(&self, source: &mut S) {
        source.closeSource()
    }

    fn getTabixFormat(&self) -> Result<TabixFormat, TribbleException> {
        <Self::Source<io::Empty> as CodecSource<Self>>::defaultTabixFormat()
    }

    fn getPathToDataFile(&self, path: &str) -> Result<String, TribbleException> {
        Ok(path.to_owned())
    }
}
