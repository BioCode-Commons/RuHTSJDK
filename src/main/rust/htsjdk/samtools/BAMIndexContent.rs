/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! One reference of a BAM index, with optional statistics in its metadata bin.
#![allow(non_snake_case)]
use super::{BAMIndexMetaData, Bin, BinningIndexContent, BinningIndexContentBinList, LinearIndex};
use std::ops::Deref;

#[derive(Clone, Debug)]
pub struct BAMIndexContent {
    index: BinningIndexContent,
    meta: Option<BAMIndexMetaData>,
    has_linear: bool,
}
impl Deref for BAMIndexContent {
    type Target = BinningIndexContent;
    fn deref(&self) -> &Self::Target {
        &self.index
    }
}
impl BAMIndexContent {
    pub fn new(
        referenceSequence: i32,
        bins: BinningIndexContentBinList,
        metaData: impl Into<Option<BAMIndexMetaData>>,
        linearIndex: impl Into<Option<LinearIndex>>,
    ) -> Self {
        let linear = linearIndex.into();
        let has_linear = linear.is_some();
        let linear = linear.unwrap_or_else(|| LinearIndex::new(referenceSequence, 0, Vec::new()));
        Self {
            index: BinningIndexContent::new(referenceSequence, bins, linear),
            meta: metaData.into(),
            has_linear,
        }
    }
    pub fn fromBins(
        referenceSequence: i32,
        bins: Vec<Option<Bin>>,
        numberOfBins: i32,
        metaData: impl Into<Option<BAMIndexMetaData>>,
        linearIndex: impl Into<Option<LinearIndex>>,
    ) -> Self {
        Self::new(
            referenceSequence,
            BinningIndexContentBinList::new(bins, numberOfBins),
            metaData,
            linearIndex,
        )
    }
    pub fn fromIndex(
        index: BinningIndexContent,
        metaData: impl Into<Option<BAMIndexMetaData>>,
    ) -> Self {
        Self {
            index,
            meta: metaData.into(),
            has_linear: true,
        }
    }
    pub fn getMetaData(&self) -> Option<&BAMIndexMetaData> {
        self.meta.as_ref()
    }
    pub fn getLinearIndexOrNull(&self) -> Option<&LinearIndex> {
        self.has_linear.then(|| self.index.getLinearIndex())
    }
}
