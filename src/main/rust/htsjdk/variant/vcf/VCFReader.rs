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

//! Query and iteration interface shared by variant file readers.
#![allow(non_snake_case)]
use super::VCFHeader;
use crate::htsjdk::{
    samtools::util::Locatable, tribble::CloseableTribbleIterator,
    variant::variantcontext::VariantContext,
};
use std::io;

/// A cursor borrows its reader so that another query cannot invalidate it.
pub trait VCFReader {
    fn getHeader(&self) -> &VCFHeader;
    fn query(
        &mut self,
        chrom: &str,
        start: i32,
        end: i32,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<VariantContext> + '_>>;
    fn queryLocus(
        &mut self,
        locus: &dyn Locatable,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<VariantContext> + '_>> {
        self.query(
            locus.getContig().unwrap_or_default(),
            locus.getStart(),
            locus.getEnd(),
        )
    }
    fn isQueryable(&mut self) -> io::Result<bool>;
    fn iterator(&mut self) -> io::Result<Box<dyn CloseableTribbleIterator<VariantContext> + '_>>;
    fn close(&mut self) -> io::Result<()>;
}
