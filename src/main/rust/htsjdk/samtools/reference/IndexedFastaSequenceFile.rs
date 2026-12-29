/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Indexed, uncompressed FASTA access. Positional queries preserve the
//! caller's seek position and the independent sequential index cursor.
#![allow(non_snake_case)]
use super::super::{
    seekablestream::{SeekableFileStream, SeekableStream},
    SAMException, SAMSequenceDictionary,
};
use super::{
    abstract_indexed_fasta_sequence_file::{indexed_reader, Positioned},
    AbstractFastaSequenceFile as Metadata, AbstractIndexedFastaSequenceFile as Indexed,
    FastaSequenceIndex, FileIdentity, ReferenceSequenceFile,
    ReferenceSequenceFileFactory as Factory,
};
use std::{io, path::Path};

pub struct IndexedFastaSequenceFile<'a>(Indexed<'a>);
struct Plain<S, const FILE_CHANNEL: bool>(S);
impl<S: SeekableStream, const FILE_CHANNEL: bool> Positioned for Plain<S, FILE_CHANNEL> {
    fn uses_file_channel(&self) -> bool {
        FILE_CHANNEL
    }
    fn read_at(&mut self, position: i64, output: &mut [u8]) -> io::Result<usize> {
        // A path-backed channel is private and every read starts with a
        // seek. Only a caller-supplied stream has a cursor to restore.
        if FILE_CHANNEL {
            self.0.seek(position)?;
            return Ok(self.0.readBuffer(output)?.max(0) as usize);
        }
        let old = self.0.position()?;
        let result = self
            .0
            .seek(position)
            .and_then(|_| self.0.readBuffer(output));
        self.0.seek(old)?;
        Ok(result?.max(0) as usize)
    }
    fn identity(&self) -> Option<FileIdentity> {
        FileIdentity::new(&self.0.file_metadata()?, None)
    }
    fn close(&mut self) -> io::Result<()> {
        self.0.close()
    }
}
impl IndexedFastaSequenceFile<'static> {
    pub fn new(path: impl AsRef<Path>) -> Result<Self, SAMException> {
        let path = path.as_ref();
        Self::withIndex(path, Indexed::load_index(path)?)
    }
    pub fn withIndex(
        path: impl AsRef<Path>,
        index: FastaSequenceIndex,
    ) -> Result<Self, SAMException> {
        let path = path.as_ref();
        Self::open(path, Metadata::new(path)?, index)
    }
    pub fn fromPaths(
        path: impl AsRef<Path>,
        dictionary: Option<&Path>,
        index: FastaSequenceIndex,
    ) -> Result<Self, SAMException> {
        let path = path.as_ref();
        Self::open(path, Metadata::fromPaths(path, dictionary)?, index)
    }
    fn open(
        path: &Path,
        metadata: Metadata,
        index: FastaSequenceIndex,
    ) -> Result<Self, SAMException> {
        Metadata::assert_readable(path)?;
        let failure = |error| {
            SAMException::withMessageAndCause(
                format!(
                    "FASTA file should be readable but is not: {}",
                    path.display()
                ),
                error,
            )
        };
        if Factory::is_block_compressed(path).map_err(failure)? {
            return Err(SAMException::withMessage(format!(
                "Indexed block-compressed FASTA file cannot be handled: {}",
                path.display()
            )));
        }
        let stream = SeekableFileStream::new(path).map_err(failure)?;
        Indexed::create(metadata, index, Plain::<_, true>(stream)).map(Self)
    }
    pub fn canCreateIndexedFastaReader(path: impl AsRef<Path>) -> bool {
        let path = path.as_ref();
        matches!(Factory::is_block_compressed(path), Ok(false))
            && path.exists()
            && Indexed::findFastaIndex(path).is_some()
    }
}
impl<'a> IndexedFastaSequenceFile<'a> {
    pub fn fromStream(
        source: impl Into<String>,
        stream: impl SeekableStream + 'a,
        index: FastaSequenceIndex,
        dictionary: Option<SAMSequenceDictionary>,
    ) -> Self {
        Self(Indexed::from_stream(
            Metadata::fromSource(source, dictionary),
            index,
            Plain::<_, false>(stream),
        ))
    }
}
indexed_reader!(IndexedFastaSequenceFile);
