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

//! Read-name selection from a set or a local plain or gzip-compressed list.
#![allow(non_snake_case)]

use super::super::{
    util::{file_uri, BufferedLineReader},
    SAMException, SAMRecord, SAMRecordError,
};
use super::SamRecordFilter;
use flate2::bufread::MultiGzDecoder;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufReader, Read},
    path::Path,
};

#[derive(Debug, Clone)]
pub struct ReadNameFilter {
    names: HashSet<String>,
    contains_null: bool,
    includeReads: bool,
}

impl ReadNameFilter {
    /// Take ownership of the supplied names, deduplicating repeated entries.
    pub fn new<S: Into<String>>(names: impl IntoIterator<Item = S>, includeReads: bool) -> Self {
        Self::fromOptionalNames(names.into_iter().map(Some), includeReads)
    }

    /// A null set member in Java matches an unset read name.
    pub fn fromOptionalNames<S: Into<String>>(
        names: impl IntoIterator<Item = Option<S>>,
        includeReads: bool,
    ) -> Self {
        let mut result = Self {
            names: HashSet::new(),
            contains_null: false,
            includeReads,
        };
        for name in names {
            if let Some(name) = name {
                result.names.insert(name.into());
            } else {
                result.contains_null = true;
            }
        }
        result
    }

    pub fn namesMut(&mut self) -> &mut HashSet<String> {
        &mut self.names
    }

    /// The File overload checks the on-disk size before decompression.
    pub fn fromFile(path: impl AsRef<Path>, includeReads: bool) -> Result<Self, SAMException> {
        let path = path.as_ref();
        let metadata = fs::metadata(path).map_err(|_| {
            SAMException::withMessage(format!("Cannot read non-existent file: {}", uri(path)))
        })?;
        if metadata.is_dir() {
            let mut directory = uri(path);
            if !directory.ends_with('/') {
                directory.push('/');
            }
            return Err(SAMException::withMessage(format!(
                "Cannot read file because it is a directory: {directory}"
            )));
        }
        let file = File::open(path).map_err(|e| {
            if e.kind() == io::ErrorKind::PermissionDenied {
                SAMException::withMessage(format!("File exists but is not readable: {}", uri(path)))
            } else {
                SAMException::withMessageAndCause(
                    format!("Error opening file: {}", path.display()),
                    e,
                )
            }
        })?;
        if metadata.len() == 0 {
            let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
            return Err(SAMException::withMessage(format!(
                "{} has length 0",
                absolute.display()
            )));
        }

        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        if [".gz", ".gzip", ".bfq"]
            .iter()
            .any(|&ext| filename.ends_with(ext))
        {
            let decoder = MultiGzDecoder::new(BufReader::new(file));
            if decoder.header().is_none() {
                return Err(SAMException::withMessage(format!(
                    "Error opening file: {}",
                    path.display()
                )));
            }
            Self::read_names(decoder, includeReads)
        } else {
            Self::read_names(file, includeReads)
        }
    }

    fn read_names(input: impl Read, includeReads: bool) -> Result<Self, SAMException> {
        let mut reader = BufferedLineReader::new(input);
        let mut names = HashSet::new();
        while let Some(line) = reader
            .readLine()
            .map_err(|e| SAMException::withMessageAndCause(e.to_string(), e))?
        {
            // Java checks trim().isEmpty() but splits the original line.
            // A leading whitespace run therefore produces an empty first token.
            if !line.trim_matches(|ch: char| ch <= ' ').is_empty() {
                let end = line
                    .find([' ', '\t', '\n', '\r', '\x0b', '\x0c'])
                    .unwrap_or(line.len());
                names.insert(line[..end].to_owned());
            }
        }
        Ok(Self {
            names,
            contains_null: false,
            includeReads,
        })
    }
}

fn uri(path: &Path) -> String {
    file_uri(path).unwrap_or_else(|_| path.display().to_string())
}

impl SamRecordFilter for ReadNameFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        let listed = record
            .tryGetReadName()?
            .map_or(self.contains_null, |name| self.names.contains(name));
        Ok(listed != self.includeReads)
    }
    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        // Both names must pass the single-record criterion.
        Ok(self.filterOut(first)? || self.filterOut(second)?)
    }
}
