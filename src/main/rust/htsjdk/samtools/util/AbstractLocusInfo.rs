/*
 * The MIT License
 *
 * Copyright (c) 2016 The Broad Institute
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

//! A one-base reference locus with observations in insertion order.
#![allow(non_snake_case)]

use super::{super::SAMSequenceRecord, AbstractRecordAndOffset, Locatable, Locus};
use std::{fmt, sync::Arc};

/// Room for this many reads is made when the first one is added.
const FIRST_CAPACITY: usize = 32;

#[derive(Debug, Clone)]
pub struct AbstractLocusInfo<E = AbstractRecordAndOffset> {
    sequence: Arc<SAMSequenceRecord>,
    position: i32,
    records: Vec<E>,
}
impl<E> AbstractLocusInfo<E> {
    pub fn new(sequence: impl Into<Arc<SAMSequenceRecord>>, position: i32) -> Self {
        Self {
            sequence: sequence.into(),
            position,
            records: Vec::new(),
        }
    }
    pub(super) fn clear(&mut self) {
        self.records.clear();
    }
    pub(super) fn move_to(&mut self, sequence: &Arc<SAMSequenceRecord>, position: i32) {
        if !Arc::ptr_eq(&self.sequence, sequence) {
            self.sequence = Arc::clone(sequence);
        }
        self.position = position;
    }
    pub fn add(&mut self, record: E) {
        if self.records.capacity() == 0 {
            self.records.reserve(FIRST_CAPACITY);
        }
        self.records.push(record);
    }
    pub fn getSequenceIndex(&self) -> i32 {
        self.sequence.getSequenceIndex()
    }
    pub fn getPosition(&self) -> i32 {
        self.position
    }
    #[deprecated(note = "Use getRecordAndOffsets")]
    pub fn getRecordAndPositions(&self) -> &[E] {
        self.getRecordAndOffsets()
    }
    pub fn getRecordAndOffsets(&self) -> &[E] {
        &self.records
    }
    pub fn getSequenceName(&self) -> Option<&str> {
        self.sequence.getSequenceName()
    }
    pub fn getSequenceLength(&self) -> i32 {
        self.sequence.getSequenceLength()
    }
    pub fn size(&self) -> i32 {
        self.records.len() as i32
    }
    pub fn isEmpty(&self) -> bool {
        self.records.is_empty()
    }
    pub fn getContig(&self) -> Option<&str> {
        self.getSequenceName()
    }
    pub fn getStart(&self) -> i32 {
        self.position
    }
    pub fn getEnd(&self) -> i32 {
        self.position
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<E> Locus for AbstractLocusInfo<E> {
    fn getSequenceIndex(&self) -> i32 {
        Self::getSequenceIndex(self)
    }
    fn getPosition(&self) -> i32 {
        self.position
    }
}
impl<E> Locatable for AbstractLocusInfo<E> {
    fn getContig(&self) -> Option<&str> {
        Self::getContig(self)
    }
    fn getStart(&self) -> i32 {
        self.position
    }
    fn getEnd(&self) -> i32 {
        self.position
    }
}
impl<E> fmt::Display for AbstractLocusInfo<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}",
            self.getSequenceName().unwrap_or("null"),
            self.position
        )
    }
}
