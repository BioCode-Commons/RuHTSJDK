/*
 * The MIT License (MIT)
 *
 * Copyright (c) 2017 Daniel Gomez-Sanchez
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */

//! Indexed FASTA on BGZF. Resolve each FAI byte offset through the GZI
//! index and restore the previous virtual offset after each read.
#![allow(non_snake_case)]
use super::super::{
    seekablestream::SeekableStream,
    util::{BlockCompressedInputStream, GZIIndex},
    SAMException, SAMSequenceDictionary,
};
use super::{
    abstract_indexed_fasta_sequence_file::{indexed_reader, Positioned},
    AbstractFastaSequenceFile as Metadata, AbstractIndexedFastaSequenceFile as Indexed,
    FastaSequenceIndex, ReferenceSequenceFile, ReferenceSequenceFileFactory as Factory,
};
use std::{io, path::Path};
pub struct BlockCompressedIndexedFastaSequenceFile<'a>(Indexed<'a>);
struct Compressed<'a> {
    stream: BlockCompressedInputStream<'a>,
    gzi: GZIIndex,
}
impl Positioned for Compressed<'_> {
    fn read_at(&mut self, position: i64, output: &mut [u8]) -> io::Result<usize> {
        let old = self.stream.getFilePointer();
        let result = self
            .stream
            .seekWithIndex(&self.gzi, position)
            .and_then(|_| self.stream.readBuffer(output));
        self.stream.seek(old)?;
        // Java reads into a fresh zero-filled array and copies the entire
        // array into the caller's buffer, even after a short read or EOF.
        let count = result?.max(0) as usize;
        output[count..].fill(0);
        Ok(count)
    }
    fn close(&mut self) -> io::Result<()> {
        self.stream.close()
    }
}
impl BlockCompressedIndexedFastaSequenceFile<'static> {
    pub fn new(path: impl AsRef<Path>) -> Result<Self, SAMException> {
        let path = path.as_ref();
        Self::withIndex(path, Indexed::load_index(path)?)
    }
    pub fn withIndex(
        path: impl AsRef<Path>,
        index: FastaSequenceIndex,
    ) -> Result<Self, SAMException> {
        let path = path.as_ref();
        let gzi =
            GZIIndex::loadIndex(GZIIndex::resolveIndexNameForBgzipFile(path)).map_err(|e| {
                SAMException::withMessageAndCause(
                    format!("Error loading GZI index for {}", path.display()),
                    e,
                )
            })?;
        Self::withIndexes(path, index, gzi)
    }
    pub fn withIndexes(
        path: impl AsRef<Path>,
        index: FastaSequenceIndex,
        gzi: GZIIndex,
    ) -> Result<Self, SAMException> {
        let path = path.as_ref();
        Self::open(path, Indexed::path_metadata(path, &index)?, index, gzi)
    }
    pub fn fromPaths(
        path: impl AsRef<Path>,
        dictionary: Option<&Path>,
        index: FastaSequenceIndex,
        gzi: GZIIndex,
    ) -> Result<Self, SAMException> {
        let path = path.as_ref();
        Self::open(
            path,
            Indexed::explicit_metadata(path, dictionary, &index)?,
            index,
            gzi,
        )
    }
    fn open(
        path: &Path,
        metadata: Metadata,
        index: FastaSequenceIndex,
        gzi: GZIIndex,
    ) -> Result<Self, SAMException> {
        let invalid = || format!("Invalid block-compressed Fasta file: {}", path.display());
        if !Factory::is_block_compressed(path)
            .map_err(|e| SAMException::withMessageAndCause(invalid(), e))?
        {
            return Err(SAMException::withMessage(invalid()));
        }
        let stream = BlockCompressedInputStream::fromFile(path).map_err(|e| {
            SAMException::withMessageAndCause(
                format!(
                    "Fasta file should be readable but is not: {}",
                    path.display()
                ),
                e,
            )
        })?;
        Ok(Self(Indexed::from_stream(
            metadata,
            index,
            Compressed { stream, gzi },
        )))
    }
}
impl<'a> BlockCompressedIndexedFastaSequenceFile<'a> {
    pub fn fromStream(
        source: impl Into<String>,
        stream: impl SeekableStream + 'a,
        index: FastaSequenceIndex,
        dictionary: Option<SAMSequenceDictionary>,
        gzi: GZIIndex,
    ) -> Self {
        let stream = BlockCompressedInputStream::fromSeekable(stream);
        Self(Indexed::from_stream(
            Metadata::fromSource(source, dictionary),
            index,
            Compressed { stream, gzi },
        ))
    }
}
indexed_reader!(BlockCompressedIndexedFastaSequenceFile);
