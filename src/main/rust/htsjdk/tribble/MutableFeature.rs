/*
 * Copyright (c) 2020, The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */

//! An owned, mutable snapshot of a feature's coordinates.
#![allow(non_snake_case)]
use super::Feature;
use crate::htsjdk::samtools::util::Locatable;

#[derive(Debug, Clone)]
pub struct MutableFeature {
    pub contig: Option<String>,
    pub start: i32,
    pub end: i32,
}

impl MutableFeature {
    pub fn new<'a>(contig: impl Into<Option<&'a str>>, start: i32, end: i32) -> Self {
        Self {
            contig: contig.into().map(str::to_owned),
            start,
            end,
        }
    }

    /// Java MutableFeature(Feature).
    pub fn fromFeature(feature: &dyn Feature) -> Self {
        Self::new(feature.getContig(), feature.getStart(), feature.getEnd())
    }

    pub fn setAll(&mut self, feature: &dyn Feature) {
        match (self.contig.as_mut(), feature.getContig()) {
            (Some(existing), Some(name)) => name.clone_into(existing),
            (_, name) => self.contig = name.map(str::to_owned),
        }
        self.start = feature.getStart();
        self.end = feature.getEnd();
    }
}

impl Locatable for MutableFeature {
    fn getContig(&self) -> Option<&str> {
        self.contig.as_deref()
    }
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
}
impl Feature for MutableFeature {}
