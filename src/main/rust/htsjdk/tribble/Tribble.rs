/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! Names for Tribble and Tabix index files. These helpers perform no file I/O.
#![allow(non_snake_case)]

use super::util::ParsingUtils;
use crate::htsjdk::samtools::util::FileExtensions;
use std::{
    env, io,
    path::{Path, PathBuf},
};

pub struct Tribble;

impl Tribble {
    pub const STANDARD_INDEX_EXTENSION: &'static str = FileExtensions::TRIBBLE_INDEX;

    /// The String overload retains relative paths and any URL query.
    pub fn indexFile(filename: &str) -> String {
        ParsingUtils::appendToPath(filename, FileExtensions::TRIBBLE_INDEX)
    }

    /// File overload. Java resolves the absolute name without following links.
    pub fn indexFileForFile(file: impl AsRef<Path>) -> io::Result<PathBuf> {
        index_path(file.as_ref(), FileExtensions::TRIBBLE_INDEX)
    }

    pub fn indexPath(path: impl AsRef<Path>) -> io::Result<PathBuf> {
        Self::indexFileForFile(path)
    }

    pub fn tabixIndexFile(filename: &str) -> String {
        ParsingUtils::appendToPath(filename, FileExtensions::TABIX_INDEX)
    }

    pub fn tabixIndexFileForFile(file: impl AsRef<Path>) -> io::Result<PathBuf> {
        index_path(file.as_ref(), FileExtensions::TABIX_INDEX)
    }

    pub fn tabixIndexPath(path: impl AsRef<Path>) -> io::Result<PathBuf> {
        Self::tabixIndexFileForFile(path)
    }
}

fn index_path(path: &Path, extension: &str) -> io::Result<PathBuf> {
    // Preserve relative "." and ".." components, as File.getAbsoluteFile does.
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else if path.as_os_str().is_empty() {
        env::current_dir()?
    } else {
        env::current_dir()?.join(path)
    };
    let mut result = absolute.into_os_string();
    result.push(extension);
    Ok(result.into())
}
