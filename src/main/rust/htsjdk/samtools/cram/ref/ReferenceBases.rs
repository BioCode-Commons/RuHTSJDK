/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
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
//! Bases for a region of a reference, with or without a copy.

use std::{
    ops::{Deref, Range},
    sync::Arc,
};

// Equivalence: EQH-CRAM-VIEW
/// The bases of a region: a part of an array that nobody can change, or an array of their own.
#[derive(Clone, Debug)]
pub struct ReferenceBases {
    array: Arc<Vec<u8>>,
    range: Range<usize>,
    /// Whether the array is a contig that the source keeps
    lent: bool,
}

impl ReferenceBases {
    /// # Panics
    /// If the range is not a part of the contig
    pub(crate) fn lend(contig: &Arc<Vec<u8>>, range: Range<usize>) -> Self {
        assert!(range.start <= range.end && range.end <= contig.len());
        Self {
            array: Arc::clone(contig),
            range,
            lent: true,
        }
    }
    pub(crate) fn array(&self) -> &Arc<Vec<u8>> {
        &self.array
    }
    /// The place of the first base in the array
    pub(crate) fn offset(&self) -> usize {
        self.range.start
    }
    pub(crate) fn is_lent(&self) -> bool {
        self.lent
    }
    /// These bases for a caller that changes them. Nobody else sees the change.
    pub(crate) fn to_mut(&mut self) -> &mut [u8] {
        if self.lent || self.range != (0..self.array.len()) {
            *self = self.to_vec().into();
        }
        Arc::make_mut(&mut self.array).as_mut_slice()
    }
    pub(crate) fn into_vec(self) -> Vec<u8> {
        if self.lent {
            return self.to_vec();
        }
        Arc::try_unwrap(self.array).unwrap_or_else(|shared| shared.to_vec())
    }
}

impl Deref for ReferenceBases {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.array[self.range.clone()]
    }
}

impl From<Vec<u8>> for ReferenceBases {
    fn from(bases: Vec<u8>) -> Self {
        Self {
            range: 0..bases.len(),
            array: Arc::new(bases),
            lent: false,
        }
    }
}
