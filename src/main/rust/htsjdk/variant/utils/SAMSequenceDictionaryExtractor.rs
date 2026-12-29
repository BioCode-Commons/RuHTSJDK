/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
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

//! Extract the file's declared sequence dictionary according to its suffix.
#![allow(non_snake_case, non_camel_case_types)]
use crate::htsjdk::{
    samtools::{
        cram::{build::CramIO, io::InputStreamUtils, structure::Container},
        reference::ReferenceSequenceFileFactory,
        util::{
            file_uri, BufferedLineReader, FileExtensions as Ext, IOUtil, IntervalList,
            RuntimeIOException,
        },
        SAMException, SAMSequenceDictionary, SAMTextHeaderCodec, SamReaderFactory,
    },
    tribble::util::ParsingUtils,
    variant::vcf::VCFFileReader,
};
use java_behavior::hash_map::JavaHashSet;
use std::{
    fmt,
    fs::File,
    io::{self, BufReader},
    path::Path,
};

/// SAMSequenceDictionaryExtractor.TYPE in declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DictionaryType {
    FASTA,
    DICTIONARY,
    CRAM,
    SAM,
    VCF,
    INTERVAL_LIST,
}
impl DictionaryType {
    pub const fn values() -> [Self; 6] {
        [
            Self::FASTA,
            Self::DICTIONARY,
            Self::CRAM,
            Self::SAM,
            Self::VCF,
            Self::INTERVAL_LIST,
        ]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::FASTA => "FASTA",
            Self::DICTIONARY => "DICTIONARY",
            Self::CRAM => "CRAM",
            Self::SAM => "SAM",
            Self::VCF => "VCF",
            Self::INTERVAL_LIST => "INTERVAL_LIST",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn applicableExtensions(self) -> &'static [&'static str] {
        match self {
            Self::FASTA => Ext::FASTA,
            Self::DICTIONARY => &[Ext::DICT],
            Self::CRAM => &[Ext::CRAM],
            Self::SAM => &[Ext::SAM, Ext::BAM],
            Self::VCF => Ext::VCF_LIST,
            Self::INTERVAL_LIST => &[Ext::INTERVAL_LIST, Ext::COMPRESSED_INTERVAL_LIST],
        }
    }
    pub fn forFile(path: impl AsRef<Path>) -> io::Result<Self> {
        let uri = IOUtil::displayUri(path.as_ref());
        for ty in Self::values() {
            if ty.applicableExtensions().iter().any(|s| uri.ends_with(s)) {
                return Ok(ty);
            }
        }
        let names = Self::values()
            .into_iter()
            .map(|ty| ty.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        Err(io::Error::other(SAMException::withMessage(format!(
            "Cannot figure out type of file {uri} from extension. Current implementation understands the following types: [{names}]"
        ))))
    }
    pub fn extractDictionary(
        self,
        path: impl AsRef<Path>,
    ) -> io::Result<Option<SAMSequenceDictionary>> {
        let path = path.as_ref();
        let name = path.to_string_lossy();
        let header = match self {
            Self::FASTA => {
                let reference = ReferenceSequenceFileFactory::getReferenceSequenceFile(path)
                    .map_err(io::Error::other)?;
                if let Some(dictionary) = reference
                    .getSequenceDictionary()
                    .map_err(io::Error::other)?
                {
                    return Ok(Some(dictionary.clone()));
                }
                return Err(io::Error::other(SAMException::withMessage(format!(
                    "Could not find dictionary next to reference file {}",
                    IOUtil::displayUri(path)
                ))));
            }
            Self::DICTIONARY => {
                let file = ParsingUtils::openInputStream(&file_uri(path)?).map_err(|e| {
                    io::Error::other(SAMException::withMessageAndCause(
                        format!("Could not open sequence dictionary file: {name}"),
                        e,
                    ))
                })?;
                let mut reader = BufferedLineReader::new(file);
                SAMTextHeaderCodec::new()
                    .decode(&mut reader, Some(&name))
                    .map_err(io::Error::other)?
            }
            Self::CRAM => {
                IOUtil::assertFileIsReadable(path).map_err(io::Error::other)?;
                let read = || {
                    let mut input = InputStreamUtils::fromReader(BufReader::new(File::open(path)?));
                    let version = CramIO::readCramHeader(&mut input)?.getCRAMVersion();
                    Container::readSAMFileHeaderContainer(&version, &mut input, Some(&name))
                };
                read().map_err(|e| io::Error::other(RuntimeIOException::withCause(e)))?
            }
            Self::SAM => SamReaderFactory::makeDefault()
                .getFileHeaderPath(path)
                .map_err(io::Error::other)?,
            Self::VCF => return VCFFileReader::getSequenceDictionary(path),
            Self::INTERVAL_LIST => {
                let intervals = IntervalList::fromPath(path)?;
                return Ok(Some(intervals.getHeader().getSequenceDictionary().clone()));
            }
        };
        Ok(Some(header.getSequenceDictionary().clone()))
    }
}
impl fmt::Display for DictionaryType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut extensions = JavaHashSet::<&str>::new();
        extensions.add_all(self.applicableExtensions().iter().copied());
        let extensions: Vec<_> = extensions.into_iter().collect();
        write!(f, "{}: [{}]", self.name(), extensions.join(", "))
    }
}

pub struct SAMSequenceDictionaryExtractor;
impl SAMSequenceDictionaryExtractor {
    pub fn extractDictionary(path: impl AsRef<Path>) -> io::Result<Option<SAMSequenceDictionary>> {
        DictionaryType::forFile(&path)?.extractDictionary(path)
    }
}
