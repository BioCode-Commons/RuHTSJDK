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

//! FASTA source selection for local paths and seekable streams.
//! Companion .dict, .fai and .gzi files are discovered using HTSJDK names.
//! Bundles specify their own local paths and do not infer missing indexes.
#![allow(non_snake_case)]
use super::super::{
    cram::io::CRAMByteReader,
    seekablestream::SeekableStream,
    util::{BlockCompressedInputStream, BufferedLineReader, FileExtensions, GZIIndex},
    SAMException, SAMSequenceDictionary, SAMTextHeaderCodec,
};
use super::{
    BlockCompressedIndexedFastaSequenceFile, FastaSequenceFile, FastaSequenceIndex,
    IndexedFastaSequenceFile, ReferenceSequenceFile,
};
use crate::htsjdk::beta::io::bundle::{Bundle, BundleResourceError, BundleResourceType};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub struct ReferenceSequenceFileFactory;
impl ReferenceSequenceFileFactory {
    pub const FASTA_EXTENSIONS: &'static [&'static str] = FileExtensions::FASTA;
    pub const FASTA_INDEX_EXTENSION: &'static str = FileExtensions::FASTA_INDEX;

    pub fn getReferenceSequenceFile(
        path: impl AsRef<Path>,
    ) -> Result<Box<dyn ReferenceSequenceFile>, SAMException> {
        Self::getReferenceSequenceFileWithOptions(path, true, true)
    }
    pub fn getReferenceSequenceFileTruncated(
        path: impl AsRef<Path>,
        truncateNamesAtWhitespace: bool,
    ) -> Result<Box<dyn ReferenceSequenceFile>, SAMException> {
        Self::getReferenceSequenceFileWithOptions(path, truncateNamesAtWhitespace, true)
    }
    pub fn getReferenceSequenceFileWithOptions(
        path: impl AsRef<Path>,
        truncateNamesAtWhitespace: bool,
        preferIndexed: bool,
    ) -> Result<Box<dyn ReferenceSequenceFile>, SAMException> {
        let path = path.as_ref();
        Self::getFastaExtension(path)?;
        if truncateNamesAtWhitespace && preferIndexed && Self::canCreateIndexedFastaReader(path)? {
            if Self::is_block_compressed(path).map_err(|error| {
                SAMException::withMessageAndCause(
                    format!("Error opening FASTA: {}", path.display()),
                    error,
                )
            })? {
                Ok(Box::new(BlockCompressedIndexedFastaSequenceFile::new(
                    path,
                )?))
            } else {
                Ok(Box::new(IndexedFastaSequenceFile::new(path)?))
            }
        } else {
            Ok(Box::new(FastaSequenceFile::new(
                path,
                truncateNamesAtWhitespace,
            )?))
        }
    }
    /// Open only those local companion resources explicitly supplied in the bundle.
    /// A secondary stream without a path is ignored, as in HTSJDK.
    pub fn getReferenceSequenceFileFromBundle(
        referenceBundle: &Bundle,
        truncateNamesAtWhitespace: bool,
        preferIndexed: bool,
    ) -> Result<Box<dyn ReferenceSequenceFile>, BundleResourceError> {
        use super::super::util::IOUtil;
        use BundleResourceError as Error;
        use BundleResourceType as Kind;
        let runtime = |message: String| Error::new("java.lang.RuntimeException", message);
        let sam = |error: SAMException| Error::new(error.getClassName(), error.to_string());
        let fasta = referenceBundle.getOrThrow(Kind::CT_HAPLOID_REFERENCE)?
            .getIOPath().ok_or_else(|| runtime(
                "The fasta bundle resource must contain a fasta resource that is backed by an IOPath.".into()
            ))?;
        let path = fasta.toPath()?;
        if !path.exists() {
            return Err(runtime(format!(
                "FASTA file {} does not exist",
                fasta.getRawInputString()
            )));
        }
        let secondary = |kind: &str, description: &str| -> Result<Option<&Path>, Error> {
            let Some(resource) = referenceBundle
                .get(kind)
                .and_then(|entry| entry.getIOPath())
            else {
                return Ok(None);
            };
            let path = resource.toPath()?;
            if !path.exists() {
                return Err(runtime(format!(
                    "{description} file {} does not exist",
                    resource.getRawInputString()
                )));
            }
            Ok(Some(path))
        };
        let dictionary = secondary(Kind::CT_REFERENCE_DICTIONARY, "Sequence dictionary")?;
        let (index, gzi) = if preferIndexed {
            if !truncateNamesAtWhitespace {
                return Err(runtime(
                    "preferIndexed option requires truncateNamesAtWhitespace".into(),
                ));
            }
            (
                secondary(Kind::CT_REFERENCE_INDEX, "FASTA index")?,
                secondary(Kind::CT_REFERENCE_INDEX_GZI, "GZI index")?,
            )
        } else {
            (None, None)
        };
        let opening = || {
            Error::new(
                "htsjdk.samtools.SAMException",
                format!("Error opening FASTA: {}", fasta.getRawInputString()),
            )
        };
        let compressed =
            IOUtil::isBlockCompressedWithExtension(path, true).map_err(|_| opening())?;
        if let Some(index) = index {
            let index = FastaSequenceIndex::open(index).map_err(|_| opening())?;
            if let Some(gzi) = gzi.filter(|_| compressed) {
                let gzi = GZIIndex::loadIndex(gzi).map_err(|_| opening())?;
                return Ok(Box::new(
                    BlockCompressedIndexedFastaSequenceFile::fromPaths(
                        path, dictionary, index, gzi,
                    )
                    .map_err(sam)?,
                ));
            }
            return Ok(Box::new(
                IndexedFastaSequenceFile::fromPaths(path, dictionary, index).map_err(sam)?,
            ));
        }
        Ok(Box::new(
            FastaSequenceFile::fromPaths(path, dictionary, truncateNamesAtWhitespace)
                .map_err(sam)?,
        ))
    }
    pub fn canCreateIndexedFastaReader(path: impl AsRef<Path>) -> Result<bool, SAMException> {
        let path = path.as_ref();
        Self::getFastaExtension(path)?;
        if !path.exists() || !Self::getFastaIndexFileName(path).exists() {
            return Ok(false);
        }
        Ok(match Self::is_block_compressed(path) {
            Ok(false) => true,
            Ok(true) => GZIIndex::resolveIndexNameForBgzipFile(path).exists(),
            Err(_) => false,
        })
    }
    pub(super) fn is_block_compressed(path: &Path) -> io::Result<bool> {
        if !FileExtensions::BLOCK_COMPRESSED
            .iter()
            .any(|ext| path.to_string_lossy().ends_with(*ext))
        {
            return Ok(false);
        }
        let mut bytes = Vec::with_capacity(18);
        File::open(path)?.take(18).read_to_end(&mut bytes)?;
        BlockCompressedInputStream::isValidFile(&mut CRAMByteReader::new(bytes))
    }
    pub fn fromStream<'a>(
        source: impl Into<String>,
        stream: impl SeekableStream + 'a,
        index: Option<FastaSequenceIndex>,
    ) -> Result<Box<dyn ReferenceSequenceFile + 'a>, SAMException> {
        Self::fromStreamWithOptions(source, stream, index, None, true)
    }
    /// The stream overload accepts an uncompressed sequence file, as in HTSJDK.
    pub fn fromStreamWithOptions<'a>(
        source: impl Into<String>,
        stream: impl SeekableStream + 'a,
        index: Option<FastaSequenceIndex>,
        dictionary: Option<SAMSequenceDictionary>,
        truncateNamesAtWhitespace: bool,
    ) -> Result<Box<dyn ReferenceSequenceFile + 'a>, SAMException> {
        if let Some(index) = index.filter(|_| truncateNamesAtWhitespace) {
            Ok(Box::new(IndexedFastaSequenceFile::fromStream(
                source, stream, index, dictionary,
            )))
        } else {
            Ok(Box::new(FastaSequenceFile::fromStream(
                source,
                stream,
                dictionary,
                truncateNamesAtWhitespace,
            )?))
        }
    }
    pub fn getDefaultDictionaryForReferenceSequence(
        path: impl AsRef<Path>,
    ) -> Result<PathBuf, SAMException> {
        let path = path.as_ref();
        let extension = Self::getFastaExtension(path)?;
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        Ok(path.with_file_name(format!(
            "{}{}",
            &filename[..filename.len() - extension.len()],
            FileExtensions::DICT
        )))
    }
    pub fn loadDictionary(input: impl Read) -> Result<Option<SAMSequenceDictionary>, SAMException> {
        let mut lines = BufferedLineReader::new(input);
        let mut header = SAMTextHeaderCodec::new()
            .decode(&mut lines, None)
            .map_err(|e| SAMException::withMessage(e.getMessage()))?;
        let dictionary = std::mem::take(header.getSequenceDictionaryMut());
        Ok((!dictionary.isEmpty()).then_some(dictionary))
    }
    pub fn getFastaExtension(path: impl AsRef<Path>) -> Result<&'static str, SAMException> {
        let path = path.as_ref();
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        FileExtensions::FASTA
            .iter()
            .copied()
            .find(|ext| filename.ends_with(*ext))
            .ok_or_else(|| {
                let absolute = std::env::current_dir().unwrap_or_default().join(path);
                SAMException::withMessage(format!(
                    "File is not a supported reference file type: {}",
                    absolute.display()
                ))
            })
    }
    pub fn getFastaIndexFileName(path: impl AsRef<Path>) -> PathBuf {
        let mut filename = path.as_ref().as_os_str().to_owned();
        filename.push(FileExtensions::FASTA_INDEX);
        PathBuf::from(filename)
    }
}
