/*
 * The MIT License
 *
 * Copyright (c) 2018 The Broad Institute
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

//! Select the FASTA output and optional FAI, GZI and dictionary destinations.
//! Stream setters transfer ownership or accept a mutable borrow. A successful
//! build moves those streams into the writer. Paths can be opened again.
#![allow(non_snake_case)]
use super::super::util::{BlockCompressedOutputStream, GZIIndex};
use super::{
    fasta_reference_writer::{Destination, Output},
    FastaReferenceWriter as Writer, FastaReferenceWriterError as Failure,
    ReferenceSequenceFileFactory as Factory,
};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Failure>;

fn create(path: &Path) -> Result<File> {
    File::create(path).map_err(|cause| Failure::open(path, cause))
}

#[derive(Default)]
struct Target<'a> {
    path: Option<PathBuf>,
    stream: Option<Output<'a>>,
}
impl<'a> Target<'a> {
    fn file(&mut self, path: impl AsRef<Path>) {
        self.path = Some(path.as_ref().to_owned());
        self.stream = None;
    }
    fn output(&mut self, stream: impl Write + 'a) {
        self.path = None;
        self.stream = Some(Box::new(stream));
    }
    fn absent(&self) -> bool {
        self.path.is_none() && self.stream.is_none()
    }
    fn open(&mut self) -> Result<Option<Output<'a>>> {
        if let Some(path) = &self.path {
            Ok(Some(Box::new(BufWriter::new(create(path)?))))
        } else {
            Ok(self.stream.take())
        }
    }
}
pub struct FastaReferenceWriterBuilder<'a> {
    fasta: Target<'a>,
    gzi: Target<'a>,
    fai: Target<'a>,
    dict: Target<'a>,
    compressed: bool,
    make_gzi: bool,
    make_fai: bool,
    make_dict: bool,
    md5: bool,
    width: i32,
    wide: bool,
}
impl Default for FastaReferenceWriterBuilder<'_> {
    fn default() -> Self {
        Self::new()
    }
}
impl<'a> FastaReferenceWriterBuilder<'a> {
    pub fn new() -> Self {
        Self {
            fasta: Target::default(),
            gzi: Target::default(),
            fai: Target::default(),
            dict: Target::default(),
            compressed: false,
            make_gzi: true,
            make_fai: true,
            make_dict: true,
            md5: true,
            width: Writer::DEFAULT_BASES_PER_LINE,
            wide: false,
        }
    }
    pub fn checkBasesPerLine(value: i32) -> Result<i32> {
        if value <= 0 {
            return Err(Failure::argument("bases per line must be 1 or greater"));
        }
        Ok(value)
    }
    pub fn setFastaFile(&mut self, path: impl AsRef<Path>) -> &mut Self {
        let path = path.as_ref();
        self.fasta.file(path);
        if [".gz", ".gzip", ".bfq"]
            .iter()
            .any(|ext| path.to_string_lossy().ends_with(*ext))
        {
            self.compressed = true;
            self.make_gzi = true;
        }
        self
    }
    pub fn setMakeFaiOutput(&mut self, enabled: bool) -> &mut Self {
        self.make_fai = enabled;
        self
    }
    pub fn setMakeDictOutput(&mut self, enabled: bool) -> &mut Self {
        self.make_dict = enabled;
        self
    }
    pub fn setMakeGziOutput(&mut self, enabled: bool) -> &mut Self {
        self.make_gzi = enabled;
        self
    }
    /// Opt into 64-bit uncompressed offsets and an implicit first block for
    /// interoperable GZI sidecars. The default follows HTSJDK 5.0.0.
    pub fn setUse64BitGziIndex(&mut self, enabled: bool) -> &mut Self {
        self.wide = enabled;
        self
    }
    pub fn setBasesPerLine(&mut self, basesPerLine: i32) -> &mut Self {
        self.width = basesPerLine;
        self
    }
    pub fn setIndexFile(&mut self, path: impl AsRef<Path>) -> &mut Self {
        self.fai.file(path);
        self
    }
    pub fn setGziIndexFile(&mut self, path: impl AsRef<Path>) -> &mut Self {
        self.gzi.file(path);
        self
    }
    pub fn setDictFile(&mut self, path: impl AsRef<Path>) -> &mut Self {
        self.dict.file(path);
        self
    }
    pub fn setFastaOutput(&mut self, output: impl Write + 'a) -> &mut Self {
        self.fasta.output(output);
        self.compressed = false;
        self.make_gzi = false;
        self
    }
    pub fn setIndexOutput(&mut self, output: impl Write + 'a) -> &mut Self {
        self.fai.output(output);
        self
    }
    pub fn setGziIndexOutput(&mut self, output: impl Write + 'a) -> &mut Self {
        self.gzi.output(output);
        self
    }
    pub fn setDictOutput(&mut self, output: impl Write + 'a) -> &mut Self {
        self.dict.output(output);
        self
    }
    pub fn getEmitMd5(&self) -> bool {
        self.md5
    }
    pub fn setEmitMd5(&mut self, value: bool) -> &mut Self {
        self.md5 = value;
        self
    }
    pub fn build(&mut self) -> Result<Writer<'a>> {
        if self.fasta.absent() {
            return Err(Failure::argument(
                "Both fastaFile and fastaOutput were null. Please set one of them to be non-null.",
            ));
        }
        if let Some(path) = &self.fasta.path {
            if self.fai.absent() && self.make_fai {
                self.fai.file(Factory::getFastaIndexFileName(path));
            }
            if self.dict.absent() && self.make_dict {
                self.dict
                    .file(Factory::getDefaultDictionaryForReferenceSequence(path)?);
            }
            if self.compressed && self.gzi.absent() && self.make_gzi {
                self.gzi.file(GZIIndex::resolveIndexNameForBgzipFile(path));
            } else if !self.compressed && !self.gzi.absent() {
                return Err(Failure::argument("Requested a gzi index but the output format fasta file was not a block compressed gzip file"));
            }
            if !self.fai.absent()
                && self.compressed
                && (self.gzi.path.is_none() || self.gzi.stream.is_some())
            {
                return Err(Failure::argument("Requested a fai index file for a block compressed output file. This index is unusable without a gzi index file as well"));
            }
        }
        Self::checkBasesPerLine(self.width)?;
        let gzi = self.gzi.open()?;
        let output = if let Some(path) = self.fasta.path.as_deref().filter(|_| self.compressed) {
            let mut fasta = BlockCompressedOutputStream::new(create(path)?, Some(path))?;
            let indexed = gzi.is_some();
            if let Some(gzi) = gzi {
                if self.wide {
                    fasta.addIndexer64(gzi)?;
                } else {
                    fasta.addIndexer(gzi)?;
                }
            }
            Destination::Bgzf(Box::new(fasta), indexed)
        } else {
            Destination::Plain(self.fasta.open()?.ok_or_else(||Failure::argument("Both fastaFile and fastaOutput were null. Please set one of them to be non-null."))?)
        };
        Writer::new(
            self.width,
            self.md5,
            output,
            self.fai.open()?,
            self.dict.open()?,
        )
    }
}
