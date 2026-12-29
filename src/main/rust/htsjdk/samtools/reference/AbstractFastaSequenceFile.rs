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

//! Shared local FASTA source metadata and dictionary lookup.
//! A default companion dictionary is loaded on first use.
#![allow(non_snake_case)]

use super::super::{
    util::{input_warnings, IOUtil},
    SAMException, SAMSequenceDictionary,
};
use super::ReferenceSequenceFileFactory as Factory;
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub struct AbstractFastaSequenceFile {
    path: Option<PathBuf>,
    source: String,
    warned_incomplete: bool,
    /// Empty until the dictionary beside the file is read.
    dictionary: OnceLock<Option<SAMSequenceDictionary>>,
}
impl AbstractFastaSequenceFile {
    pub fn new(path: impl AsRef<Path>) -> Result<Self, SAMException> {
        Ok(Self::with_dictionary(path.as_ref(), OnceLock::new()))
    }
    pub fn fromPaths(
        path: impl AsRef<Path>,
        dictionary: Option<&Path>,
    ) -> Result<Self, SAMException> {
        let dictionary = Self::loadSequenceDictionary(dictionary)?;
        Ok(Self::with_dictionary(path.as_ref(), dictionary.into()))
    }
    fn with_dictionary(path: &Path, dictionary: OnceLock<Option<SAMSequenceDictionary>>) -> Self {
        Self {
            path: Some(path.to_owned()),
            source: IOUtil::displayPath(path).display().to_string(),
            warned_incomplete: false,
            dictionary,
        }
    }
    pub fn fromSource(
        source: impl Into<String>,
        dictionary: Option<SAMSequenceDictionary>,
    ) -> Self {
        Self {
            path: None,
            source: source.into(),
            warned_incomplete: false,
            dictionary: dictionary.into(),
        }
    }
    pub fn findSequenceDictionary(path: impl AsRef<Path>) -> Result<Option<PathBuf>, SAMException> {
        let path = path.as_ref();
        let first = Factory::getDefaultDictionaryForReferenceSequence(path)?;
        if first.exists() {
            return Ok(Some(first));
        }
        let mut alternate = path.as_os_str().to_owned();
        alternate.push(".dict");
        let alternate = PathBuf::from(alternate);
        Ok(alternate.exists().then_some(alternate))
    }
    pub(super) fn assert_readable(path: &Path) -> Result<(), SAMException> {
        IOUtil::assertFileIsReadable(path)
            .map_err(|e| SAMException::withClassName(e.className(), e.getMessage()))
    }
    pub fn loadSequenceDictionary(
        path: Option<&Path>,
    ) -> Result<Option<SAMSequenceDictionary>, SAMException> {
        let Some(path) = path else { return Ok(None) };
        Self::assert_readable(path)?;
        let input = File::open(path).map_err(|error| {
            SAMException::withMessageAndCause(
                format!(
                    "Could not open sequence dictionary file: {}",
                    path.display()
                ),
                error,
            )
        })?;
        Factory::loadDictionary(input)
    }
    // Equivalence: EQH-FASTA-WARNINGS
    /// Warn once per reader, even if several windows overlap the missing bases.
    #[cold]
    pub(super) fn warn_incomplete(&mut self, reason: &str) {
        if !self.warned_incomplete {
            self.warned_incomplete = true;
            input_warnings::warn(&self.source, reason);
        }
    }
    /// Whether `warn_incomplete` was called.
    pub(super) fn is_incomplete(&self) -> bool {
        self.warned_incomplete
    }
    pub fn getPath(&self) -> Option<&Path> {
        self.path.as_deref()
    }
    pub fn getSource(&self) -> &str {
        &self.source
    }
    pub fn getAbsolutePath(&self) -> Option<&str> {
        self.path.as_ref().map(|_| self.source.as_str())
    }
    /// Look for the dictionary beside the file and read it. A failure is not
    /// kept: the next call tries again.
    pub fn getSequenceDictionary(&self) -> Result<Option<&SAMSequenceDictionary>, SAMException> {
        if self.dictionary.get().is_none() {
            let dictionary = match &self.path {
                Some(path) => {
                    let dictionary = Self::findSequenceDictionary(path)?;
                    Self::loadSequenceDictionary(dictionary.as_deref())?
                }
                None => None,
            };
            let _ = self.dictionary.set(dictionary);
        }
        Ok(self.dictionary.get().and_then(Option::as_ref))
    }
    pub fn toString(&self) -> String {
        self.source.clone()
    }
    pub fn isIndexed(&self) -> bool {
        false
    }
    pub(super) fn unindexed(&self) -> SAMException {
        SAMException::unsupportedOperation(format!(
            "Index does not appear to exist for {}.  samtools faidx can be used to create an index",
            self.source
        ))
    }
}
