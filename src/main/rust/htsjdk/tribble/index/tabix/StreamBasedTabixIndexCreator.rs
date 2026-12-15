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

//! An all-reference creator whose finalized index can write to a supplied
//! stream instead of deriving a destination from a feature path.
#![allow(non_snake_case)]

use super::{AllRefsTabixIndexCreator, TabixFormat, TabixIndex};
use crate::htsjdk::{
    samtools::SAMSequenceDictionary,
    tribble::{
        index::{Block, Index, IndexCreator},
        util::LittleEndianOutputStream,
        Feature,
    },
};
use std::{
    cell::RefCell,
    io::{self, Write},
    ops::{Deref, DerefMut},
    path::Path,
    rc::Rc,
};

pub struct StreamBasedTabixIndexCreator<'a, W: Write> {
    creator: AllRefsTabixIndexCreator<'a>,
    output: Rc<RefCell<W>>,
}
impl<'a, W: Write> StreamBasedTabixIndexCreator<'a, W> {
    pub fn new(dictionary: &'a SAMSequenceDictionary, format: TabixFormat, output: W) -> Self {
        Self {
            creator: AllRefsTabixIndexCreator::new(dictionary, format),
            output: Rc::new(RefCell::new(output)),
        }
    }
}
impl<W: Write> IndexCreator for StreamBasedTabixIndexCreator<'_, W> {
    type Output = StreamBasedTabixIndex<W>;
    fn addFeature(&mut self, feature: &dyn Feature, file_position: i64) -> io::Result<()> {
        self.creator.addFeature(feature, file_position)
    }
    fn finalizeIndex(&mut self, final_file_position: i64) -> io::Result<Self::Output> {
        let index = self.creator.finalizeIndex(final_file_position)?;
        Ok(StreamBasedTabixIndex {
            index,
            output: self.output.clone(),
        })
    }
}

/// The nested creator output. Only writeBasedOnFeaturePath and the
/// corresponding File overload redirect writes to the original stream.
pub struct StreamBasedTabixIndex<W: Write> {
    index: TabixIndex,
    output: Rc<RefCell<W>>,
}
impl<W: Write> StreamBasedTabixIndex<W> {
    pub fn getProperties(&self) -> Option<&[(String, String)]> {
        None
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool
    where
        W: 'a,
    {
        other.into().is_some_and(|other| self.index == other.index)
    }
}
impl<W: Write> Deref for StreamBasedTabixIndex<W> {
    type Target = TabixIndex;
    fn deref(&self) -> &Self::Target {
        &self.index
    }
}
impl<W: Write> DerefMut for StreamBasedTabixIndex<W> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.index
    }
}
impl<W: Write> Index for StreamBasedTabixIndex<W> {
    fn getBlocks(&self, chr: &str, start: i32, end: i32) -> io::Result<Vec<Block>> {
        self.index.getBlocks(chr, start, end)
    }
    fn isCurrentVersion(&self) -> bool {
        self.index.isCurrentVersion()
    }
    fn getSequenceNames(&self) -> Vec<&str> {
        self.index.getSequenceNames()
    }
    fn containsChromosome(&self, chr: &str) -> bool {
        self.index.containsChromosome(chr)
    }
    fn getProperties(&self) -> &[(String, String)] {
        &[]
    }
    fn equalsIgnoreProperties(&self, other: &Self) -> bool {
        self.index.equalsIgnoreProperties(&other.index)
    }
    fn write<T: Write>(&self, output: &mut LittleEndianOutputStream<T>) -> io::Result<()> {
        self.index.write(output)
    }
    fn writePath(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.index.writePath(path)
    }
    fn writeBasedOnFeaturePath(&self, _feature_path: impl AsRef<Path>) -> io::Result<()> {
        let mut output = self
            .output
            .try_borrow_mut()
            .map_err(|_| io::Error::other("Tabix destination already in use"))?;
        self.index.writeCompressed(&mut *output)
    }
}
