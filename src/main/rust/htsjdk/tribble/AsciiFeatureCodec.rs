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

//! ASCII feature sources. A normal reader decodes UTF-8, while the indexed
//! reader retains the offset of the next line during lookahead.
#![allow(non_snake_case)]

use super::{
    readers::{
        AsciiLineReader, AsciiLineReaderIterator, LineIterator, LineIteratorImpl,
        SynchronousLineReader,
    },
    CodecSource, FeatureCodec, FeatureCodecHeader,
};
use crate::htsjdk::samtools::util::BlockCompressedInputStream;
use std::io::{self, Read};

pub trait AsciiFeatureCodec: FeatureCodec {
    /// The String overload of decode.
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<Self::Record>>;

    /// A Tabix reader may transfer its buffer to a successfully decoded
    /// feature. Leave the original line intact on failure for diagnostics.
    #[doc(hidden)]
    fn decodeLineBuffer(&mut self, line: &mut String) -> io::Result<Option<Self::Record>> {
        self.decodeLine(line)
    }

    /// Indexed ASCII input can carry a validated VCF prefix for this line.
    /// All ordinary codecs still receive their original mutable text.
    #[doc(hidden)]
    fn decodeIndexedBlock(
        &mut self,
        line: &mut String,
        _prefix: (usize, usize, i32, i32),
    ) -> io::Result<Option<Self::Record>> {
        self.decodeLineBuffer(line)
    }

    fn readActualHeader(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Header>>;

    fn decodeIterator(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Record>> {
        self.decodeLine(&source.nextLine()?)
    }

    fn readLineHeader(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<FeatureCodecHeader<Self::Header>> {
        let value = self.readActualHeader(source)?;
        FeatureCodecHeader::new(value, FeatureCodecHeader::<Self::Header>::NO_HEADER_END)
            .map_err(io::Error::other)
    }

    /// Preserve the position of an existing AsciiLineReader or
    /// PositionalBufferedStream passed to the Java stream factory.
    fn makeIndexableSourceFromReader<R: Read>(
        &self,
        stream: impl Into<AsciiLineReader<R>>,
    ) -> io::Result<AsciiLineReaderIterator<R>> {
        AsciiLineReaderIterator::new(stream)
    }

    /// Preserve the virtual offset of a block-compressed input.
    fn makeIndexableSourceFromBgzf<'a>(
        &self,
        stream: BlockCompressedInputStream<'a>,
    ) -> io::Result<AsciiLineReaderIterator<BlockCompressedInputStream<'a>>> {
        self.makeIndexableSourceFromReader(stream)
    }
}

impl<C: AsciiFeatureCodec, R: Read> CodecSource<C> for LineIteratorImpl<SynchronousLineReader<R>> {
    type Input = R;
    fn fromStream(input: R) -> io::Result<Self> {
        Ok(Self::new(SynchronousLineReader::new(input)))
    }
    fn decodeRecord(&mut self, codec: &mut C) -> io::Result<Option<C::Record>> {
        codec.decodeIterator(self)
    }
    fn readSourceHeader(&mut self, codec: &mut C) -> io::Result<FeatureCodecHeader<C::Header>> {
        codec.readLineHeader(self)
    }
    fn sourceDone(&mut self) -> io::Result<bool> {
        Ok(!self.hasNext()?)
    }
    fn closeSource(&mut self) {
        self.close();
    }
}

impl<C: AsciiFeatureCodec, R: Read> CodecSource<C> for AsciiLineReaderIterator<R> {
    type Input = R;
    fn fromStream(input: R) -> io::Result<Self> {
        Self::new(AsciiLineReader::new(input))
    }
    fn decodeRecord(&mut self, codec: &mut C) -> io::Result<Option<C::Record>> {
        codec.decodeIterator(self)
    }
    fn readSourceHeader(&mut self, codec: &mut C) -> io::Result<FeatureCodecHeader<C::Header>> {
        codec.readLineHeader(self)
    }
    fn sourceDone(&mut self) -> io::Result<bool> {
        Ok(!self.hasNext()?)
    }
    fn closeSource(&mut self) {
        self.close();
    }
}
