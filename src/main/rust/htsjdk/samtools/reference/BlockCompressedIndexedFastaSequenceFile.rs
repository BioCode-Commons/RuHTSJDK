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
//! index. Preserve the virtual offset on caller-supplied streams.
#![allow(non_snake_case)]
use super::super::{
    seekablestream::SeekableStream,
    util::{BlockCompressedInputStream, GZIIndex},
    SAMException, SAMSequenceDictionary,
};
use super::{
    abstract_indexed_fasta_sequence_file::{indexed_reader, Positioned},
    AbstractFastaSequenceFile as Metadata, AbstractIndexedFastaSequenceFile as Indexed,
    FastaSequenceIndex, FileIdentity, ReferenceSequenceFile,
    ReferenceSequenceFileFactory as Factory,
};
use std::{io, path::Path, sync::Arc};
pub struct BlockCompressedIndexedFastaSequenceFile<'a>(Indexed<'a>);
struct Compressed<'a> {
    stream: BlockCompressedInputStream<'a>,
    gzi: Arc<GZIIndex>,
    cursor: Cursor,
}

enum Cursor {
    /// Return to the old position after each read, as Java does.
    Returning,
    /// The same for the first read. The file is `Private` then, unless something was wrong.
    CheckStart,
    /// Nobody else uses the file, so the last block can stay for the next
    /// read. Java would have returned to this position.
    Private(i64),
}
impl Compressed<'_> {
    fn read_from(&mut self, position: i64, output: &mut [u8]) -> io::Result<i32> {
        let offset = self
            .gzi
            .getVirtualOffsetForSeek(position)
            .map_err(|message| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    SAMException::illegalArgument(message),
                )
            })?;
        if let Cursor::Private(_) = self.cursor {
            self.stream.seekAfresh(offset)?;
        } else {
            self.stream.seek(offset)?;
        }
        self.stream.readBuffer(output)
    }
    fn read_and_return(&mut self, position: i64, output: &mut [u8]) -> io::Result<i32> {
        let old = self.stream.filePointer()?;
        let result = self.read_from(position, output);
        // This can detect a corrupt first block, even when the requested
        // region is elsewhere.
        let returned = self.stream.seek(old);
        if let Cursor::CheckStart = self.cursor {
            let regular = result.is_ok() && returned.is_ok() && !self.stream.depends_on_order();
            self.cursor = if regular {
                Cursor::Private(self.stream.filePointer()?)
            } else {
                Cursor::Returning
            };
        }
        returned.and(result)
    }
}
impl Positioned for Compressed<'_> {
    // Equivalence: EQH-FASTA-INDEXED
    fn read_at(&mut self, position: i64, output: &mut [u8]) -> io::Result<usize> {
        let count = match self.cursor {
            Cursor::Private(start) => match self.read_from(position, output) {
                Ok(count) if !self.stream.depends_on_order() => count,
                // A failure can leave a damaged block and another position of the file behind.
                // Short data are filled up with those of the block before. In Java that is the
                // first block, or one read after it. So start again from there and do the same as
                // Java, now and for all later reads.
                _ => {
                    self.cursor = Cursor::Returning;
                    self.stream.seekWithoutCache(start)?;
                    self.read_and_return(position, output)?
                }
            },
            _ => self.read_and_return(position, output)?,
        };
        let n = count.max(0) as usize;
        // The Java reader puts the entire temporary array into the channel buffer.
        output[n..].fill(0);
        Ok(n)
    }
    fn identity(&self) -> Option<FileIdentity> {
        if let Cursor::Returning = self.cursor {
            return None;
        }
        FileIdentity::new(&self.stream.file_metadata()?, Some(&self.gzi))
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
                if e.kind() == io::ErrorKind::UnexpectedEof {
                    return SAMException::classOnly("java.nio.BufferUnderflowException");
                }
                // Java wraps an IOException only.
                e.downcast().unwrap_or_else(|e| {
                    SAMException::withMessageAndCause(
                        format!("Error loading GZI index for {}", path.display()),
                        e,
                    )
                })
            })?;
        Self::withIndexes(path, index, gzi)
    }
    pub fn withIndexes(
        path: impl AsRef<Path>,
        index: FastaSequenceIndex,
        gzi: GZIIndex,
    ) -> Result<Self, SAMException> {
        let path = path.as_ref();
        Self::open(path, Metadata::new(path)?, index, gzi)
    }
    pub fn fromPaths(
        path: impl AsRef<Path>,
        dictionary: Option<&Path>,
        index: FastaSequenceIndex,
        gzi: GZIIndex,
    ) -> Result<Self, SAMException> {
        let path = path.as_ref();
        Self::open(path, Metadata::fromPaths(path, dictionary)?, index, gzi)
    }
    fn open(
        path: &Path,
        metadata: Metadata,
        index: FastaSequenceIndex,
        gzi: GZIIndex,
    ) -> Result<Self, SAMException> {
        Metadata::assert_readable(path)?;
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
        Indexed::create(
            metadata,
            index,
            Compressed {
                stream,
                gzi: Arc::new(gzi),
                cursor: Cursor::CheckStart,
            },
        )
        .map(Self)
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
            Compressed {
                stream,
                gzi: Arc::new(gzi),
                cursor: Cursor::Returning,
            },
        ))
    }
}
indexed_reader!(BlockCompressedIndexedFastaSequenceFile);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{
        seekablestream::SeekableMemoryStream, util::BlockCompressedOutputStream,
    };
    use std::io::Write;

    const SIZE: usize = 150;

    /// Members of equal and of other sizes, and where they start.
    fn members() -> (Vec<u8>, GZIIndex) {
        let (mut file, mut index) = (Vec::new(), Vec::new());
        let mut stream = BlockCompressedOutputStream::new(&mut file, None).unwrap();
        for (i, size) in [SIZE, SIZE, SIZE, SIZE - 1, SIZE + 1]
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                index.extend(((stream.getFilePointer() >> 16) as u64).to_le_bytes());
                index.extend(((i * SIZE) as u64).to_le_bytes());
            }
            let bases = (0..size).map(|j| b"ACGTNacgt"[(j * j + j / 7 + i * 5) % 9]);
            stream.write_all(&bases.collect::<Vec<_>>()).unwrap();
            stream.flush().unwrap();
        }
        stream.close().unwrap();
        drop(stream);
        let blocks = (index.len() as u64 / 16).to_le_bytes();
        let index = GZIIndex::loadIndexFrom(None, &[&blocks[..], &index].concat()[..]).unwrap();
        (file, index)
    }

    // Returning after each read is what Java does.
    #[test]
    fn nothing_is_reused_after_a_damaged_block() {
        let (file, gzi) = members();
        let trace = |file: &[u8], cursor| {
            let stream = SeekableMemoryStream::new(file.to_vec(), "memory");
            let stream = BlockCompressedInputStream::fromSeekable(stream);
            let gzi = gzi.clone();
            let mut reader = Compressed {
                stream,
                gzi: Arc::new(gzi),
                cursor,
            };
            let mut windows = Vec::new();
            for block in [3, 1, 1, 2, 0, 2, 1, 2, 4, 2, 1, 0, 3, 1] {
                for length in [20, SIZE] {
                    let mut bases = vec![b'.'; length];
                    let read = reader.read_at((block * SIZE + 30) as i64, &mut bases);
                    windows.push((read.map_err(|e| e.to_string()), bases));
                }
            }
            windows
        };
        // Data, checksum and the lower half of ISIZE in the first two members. Other places can
        // make a member so large that this takes minutes.
        let starts = gzi.getIndexEntries();
        let starts = [0, 1].map(|i| starts[i].getCompressedOffset() as usize);
        for damaged in (18..starts[0] - 2).chain(starts[0] + 18..starts[1] - 2) {
            for change in [1, 0x10] {
                let mut file = file.clone();
                file[damaged] ^= change;
                let expected = trace(&file, Cursor::Returning);
                let found = trace(&file, Cursor::CheckStart);
                for (n, (found, expected)) in found.iter().zip(&expected).enumerate() {
                    assert_eq!(found.0, expected.0, "byte {damaged}, {change}, window {n}");
                    if found.0.is_ok() {
                        assert_eq!(found.1, expected.1, "byte {damaged}, {change}, window {n}");
                    }
                }
            }
        }
    }
}
