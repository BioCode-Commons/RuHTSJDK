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

//! Lookup and serialization shared by Tribble feature indexes.
#![allow(non_snake_case)]
use super::Block;
use crate::htsjdk::{samtools::util::IOUtil, tribble::util::LittleEndianOutputStream};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

pub trait Index {
    fn getBlocks(&self, chr: &str, start: i32, end: i32) -> io::Result<Vec<Block>>;
    fn isCurrentVersion(&self) -> bool;
    fn getSequenceNames(&self) -> Vec<&str>;
    fn containsChromosome(&self, chr: &str) -> bool;
    /// The caller owns the output and is responsible for closing it.
    fn write<W: Write>(&self, stream: &mut LittleEndianOutputStream<W>) -> io::Result<()>;
    fn writeFile(&self, file: impl AsRef<Path>) -> io::Result<()> {
        self.writePath(file)
    }
    fn writePath(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        let file = File::create(path).map_err(IOUtil::unopened(path))?;
        let mut output = LittleEndianOutputStream::new(BufWriter::new(file));
        self.write(&mut output)?;
        output.close()
    }
    fn writeBasedOnFeatureFile(&self, file: impl AsRef<Path>) -> io::Result<()> {
        self.writeBasedOnFeaturePath(file)
    }
    fn writeBasedOnFeaturePath(&self, path: impl AsRef<Path>) -> io::Result<()>;
    /// Entries are exposed in the order in which they will be written.
    fn getProperties(&self) -> &[(String, String)];
    fn equalsIgnoreProperties(&self, other: &Self) -> bool;
}
