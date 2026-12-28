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
//! The Rust reference trait borrows the resulting dictionary, so a malformed
//! companion dictionary is reported at open time.
#![allow(non_snake_case)]

use super::super::{SAMException, SAMSequenceDictionary};
use super::ReferenceSequenceFileFactory as Factory;
use std::{
    fs::File,
    path::{Path, PathBuf},
};

pub struct AbstractFastaSequenceFile {
    path: Option<PathBuf>,
    source: String,
    dictionary: Option<SAMSequenceDictionary>,
}
impl AbstractFastaSequenceFile {
    pub fn new(path: impl AsRef<Path>) -> Result<Self, SAMException> {
        let path = path.as_ref();
        let dictionary = Self::findSequenceDictionary(path)?;
        Self::fromPaths(path, dictionary.as_deref())
    }
    pub fn fromPaths(
        path: impl AsRef<Path>,
        dictionary: Option<&Path>,
    ) -> Result<Self, SAMException> {
        let path = path.as_ref();
        let source = std::env::current_dir()
            .map_err(SAMException::withCause)?
            .join(path)
            .display()
            .to_string();
        Ok(Self {
            path: Some(path.to_owned()),
            source,
            dictionary: Self::loadSequenceDictionary(dictionary)?,
        })
    }
    pub fn fromSource(
        source: impl Into<String>,
        dictionary: Option<SAMSequenceDictionary>,
    ) -> Self {
        Self {
            path: None,
            source: source.into(),
            dictionary,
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
    pub(super) fn findAndLoadSequenceDictionary(
        &mut self,
        path: &Path,
    ) -> Result<(), SAMException> {
        let dictionary = Self::findSequenceDictionary(path)?;
        self.dictionary = Self::loadSequenceDictionary(dictionary.as_deref())?;
        Ok(())
    }
    pub fn loadSequenceDictionary(
        path: Option<&Path>,
    ) -> Result<Option<SAMSequenceDictionary>, SAMException> {
        let Some(path) = path else { return Ok(None) };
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
    pub fn getPath(&self) -> Option<&Path> {
        self.path.as_deref()
    }
    pub fn getSource(&self) -> &str {
        &self.source
    }
    pub fn getAbsolutePath(&self) -> Option<&str> {
        self.path.as_ref().map(|_| self.source.as_str())
    }
    pub fn getSequenceDictionary(&self) -> Option<&SAMSequenceDictionary> {
        self.dictionary.as_ref()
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
