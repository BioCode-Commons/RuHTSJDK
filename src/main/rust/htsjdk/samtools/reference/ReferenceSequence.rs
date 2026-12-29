/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! A reference sequence or contiguous subsequence with its original dictionary index.
#![allow(non_snake_case)]

use crate::htsjdk::beta::plugin::HtsRecord;
use std::fmt;

#[derive(Debug)]
pub struct ReferenceSequence {
    name: String,
    contig_index: i32,
    bases: Vec<u8>,
}

impl HtsRecord for ReferenceSequence {}

impl ReferenceSequence {
    /// Java ReferenceSequence(String, int, byte[]). Moving in a Vec preserves
    /// the allocation, the original case and any masking information.
    pub fn new(name: impl Into<String>, index: i32, bases: impl Into<Vec<u8>>) -> Self {
        Self {
            name: name.into(),
            contig_index: index,
            bases: bases.into(),
        }
    }

    pub fn getName(&self) -> &str {
        &self.name
    }

    /// Borrow the stored bytes directly.
    pub fn getBases(&self) -> &[u8] {
        &self.bases
    }

    pub(crate) fn into_bases(self) -> Vec<u8> {
        self.bases
    }

    /// Mutable access to the same fixed-length array returned by Java getBases().
    pub fn getBasesMut(&mut self) -> &mut [u8] {
        &mut self.bases
    }

    /// HTSJDK StringUtil.bytesToString maps each unsigned byte to one character.
    pub fn getBaseString(&self) -> String {
        self.bases.iter().copied().map(char::from).collect()
    }

    pub const fn getContigIndex(&self) -> i32 {
        self.contig_index
    }

    pub fn length(&self) -> i32 {
        self.bases.len() as i32
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for ReferenceSequence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ReferenceSequence {}", self.getName())
    }
}
