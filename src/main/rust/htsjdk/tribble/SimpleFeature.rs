/*
 * Copyright (c) 2012, The Broad Institute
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

//! An immutable feature with an optional contig name.
#![allow(non_snake_case)]
use super::Feature;
use crate::htsjdk::samtools::util::Locatable;

#[derive(Debug, Clone)]
pub struct SimpleFeature {
    contig: Option<String>,
    start: i32,
    end: i32,
}

impl SimpleFeature {
    pub fn new<'a>(contig: impl Into<Option<&'a str>>, start: i32, end: i32) -> Self {
        Self {
            contig: contig.into().map(str::to_owned),
            start,
            end,
        }
    }
}

impl Locatable for SimpleFeature {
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
impl Feature for SimpleFeature {}
