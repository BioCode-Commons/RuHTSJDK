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

//! Build a typed index from features and their start offsets.
#![allow(non_snake_case)]
use super::Index;
use crate::htsjdk::{samtools::SAMSequenceDictionary, tribble::Feature};
use std::io;

pub trait IndexCreator {
    type Output: Index;
    fn addFeature(&mut self, feature: &dyn Feature, file_position: i64) -> io::Result<()>;
    fn finalizeIndex(&mut self, final_file_position: i64) -> io::Result<Self::Output>;
    /// Add a feature of a block-compressed file whose last blocks have no address yet. The
    /// position is a mark: it orders positions, and `locate` gives the file pointer, for which
    /// it can have to wait. By default this happens for every feature.
    #[doc(hidden)]
    fn addFeatureAt(
        &mut self,
        feature: &dyn Feature,
        mark: i64,
        locate: &dyn Fn(i64) -> i64,
    ) -> io::Result<()> {
        self.addFeature(feature, locate(mark))
    }
    /// Replace all marks by file pointers. This precedes `finalizeIndex`.
    #[doc(hidden)]
    fn relocate(&mut self, _locate: &dyn Fn(i64) -> i64) {}
    fn setIndexSequenceDictionary(&mut self, _dictionary: &SAMSequenceDictionary) {}
}
