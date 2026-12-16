/*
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

//! Streaming variants with the one-element lookahead used by HTSJDK.
#![allow(non_snake_case)]
use super::VCFHeader;
use crate::htsjdk::{samtools::util::CloseableIterator, variant::variantcontext::VariantContext};
use std::io;

pub trait VCFIterator: CloseableIterator<Item = io::Result<VariantContext>> {
    fn getHeader(&self) -> &VCFHeader;
    /// Like AbstractIterator.peek(), this does not prime the iterator.
    fn peek(&self) -> Option<&VariantContext>;
    /// A fallible form of hasNext. The CloseableIterator form reports
    /// pending errors as a next item so normal Rust iteration can yield them.
    fn tryHasNext(&mut self) -> io::Result<bool>;
    /// Java next() with an explicit NoSuchElementException at EOF.
    fn nextRecord(&mut self) -> io::Result<VariantContext>;
}
