/*
 * Copyright (c) 2012 The Broad Institute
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
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Buffer out-of-order variants by a configurable start-position distance.
#![allow(non_snake_case)]
use super::{super::VariantContext, SortingVariantContextWriterBase, VariantContextWriter};
use crate::htsjdk::variant::vcf::VCFHeader;
use std::{
    fmt, io,
    ops::{Deref, DerefMut},
};

pub struct SortingVariantContextWriter<W>(SortingVariantContextWriterBase<W>);
impl<W: VariantContextWriter> SortingVariantContextWriter<W> {
    pub fn new(innerWriter: W, maxCachingStartDistance: i32) -> Self {
        Self::withOwnership(innerWriter, maxCachingStartDistance, false)
    }
    pub fn withOwnership(
        innerWriter: W,
        maxCachingStartDistance: i32,
        takeOwnershipOfInner: bool,
    ) -> Self {
        let mut base =
            SortingVariantContextWriterBase::withOwnership(innerWriter, takeOwnershipOfInner);
        base.distance = Some(maxCachingStartDistance);
        Self(base)
    }
}
impl<W> Deref for SortingVariantContextWriter<W> {
    type Target = SortingVariantContextWriterBase<W>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl<W> DerefMut for SortingVariantContextWriter<W> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl<W: VariantContextWriter> VariantContextWriter for SortingVariantContextWriter<W> {
    fn writeHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.0.writeHeader(header)
    }
    fn close(&mut self) -> io::Result<()> {
        self.0.close()
    }
    fn checkError(&self) -> bool {
        false
    }
    fn add(&mut self, vc: VariantContext) -> io::Result<()> {
        self.0.add(vc)
    }
    fn setHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.0.setHeader(header)
    }
    fn settle(&mut self) -> io::Result<()> {
        self.0.settle()
    }
}
impl<W> fmt::Display for SortingVariantContextWriter<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("htsjdk.variant.variantcontext.writer.SortingVariantContextWriter")
    }
}
