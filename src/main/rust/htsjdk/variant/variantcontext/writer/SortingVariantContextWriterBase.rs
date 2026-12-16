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

//! Queue and chromosome transition rules of the legacy sorting writer.
//! Java's PriorityBlockingQueue breaks start-position ties according to
//! its binary heap layout. The same sift operations preserve that order.
#![allow(non_snake_case)]
use super::{
    super::{VariantContext, VariantContextError},
    VariantContextWriter,
};
use crate::htsjdk::variant::vcf::VCFHeader;
use std::{collections::HashSet, fmt, io};

pub struct SortingVariantContextWriterBase<W> {
    inner: W,
    queue: Vec<VariantContext>,
    finished: HashSet<String>,
    take_ownership: bool,
    most_upstream: Option<i32>,
    pub(super) distance: Option<i32>,
}
fn argument(message: String) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        VariantContextError::argument(message),
    )
}
fn before(left: &VariantContext, right: &VariantContext) -> bool {
    left.getStart().wrapping_sub(right.getStart()) < 0
}
impl<W: VariantContextWriter> SortingVariantContextWriterBase<W> {
    pub const BEFORE_MOST_UPSTREAM_LOC: i32 = 0;
    pub fn new(inner: W) -> Self {
        Self::withOwnership(inner, false)
    }
    pub fn withOwnership(inner: W, takeOwnershipOfInner: bool) -> Self {
        Self {
            inner,
            queue: Vec::new(),
            finished: HashSet::new(),
            take_ownership: takeOwnershipOfInner,
            most_upstream: Some(Self::BEFORE_MOST_UPSTREAM_LOC),
            distance: None,
        }
    }
    pub fn mostUpstreamWritableLoc(&self) -> Option<i32> {
        self.most_upstream
    }
    pub fn setMostUpstreamWritableLoc(&mut self, loc: Option<i32>) {
        self.most_upstream = loc;
    }
    pub fn innerWriter(&self) -> &W {
        &self.inner
    }
    pub fn noteCurrentRecord(&mut self, vc: &VariantContext) -> io::Result<()> {
        if let Some(limit) = self.most_upstream {
            if vc.getStart() < limit {
                return Err(argument(format!("Permitted to write any record upstream of position {limit}, but a record at {}:{} was just added.",vc.getContig(),vc.getStart())));
            }
        }
        if let Some(distance) = self.distance {
            self.most_upstream = Some(
                vc.getStart()
                    .wrapping_sub(distance)
                    .max(Self::BEFORE_MOST_UPSTREAM_LOC),
            );
        }
        Ok(())
    }
    fn offer(&mut self, vc: VariantContext) {
        let mut i = self.queue.len();
        self.queue.push(vc);
        while i > 0 {
            let parent = (i - 1) / 2;
            if !before(&self.queue[i], &self.queue[parent]) {
                break;
            }
            self.queue.swap(i, parent);
            i = parent;
        }
    }
    fn poll(&mut self) -> VariantContext {
        let first = self.queue.swap_remove(0);
        let mut i = 0;
        while i < self.queue.len() / 2 {
            let left = 2 * i + 1;
            let right = left + 1;
            let child = if right < self.queue.len()
                && self.queue[left]
                    .getStart()
                    .wrapping_sub(self.queue[right].getStart())
                    > 0
            {
                right
            } else {
                left
            };
            if self.queue[i]
                .getStart()
                .wrapping_sub(self.queue[child].getStart())
                <= 0
            {
                break;
            }
            self.queue.swap(i, child);
            i = child;
        }
        first
    }
    fn emit_records(&mut self, force: bool) -> io::Result<()> {
        while let Some(first) = self.queue.first() {
            if !force
                && self
                    .most_upstream
                    .is_some_and(|limit| first.getStart() > limit)
            {
                break;
            }
            let next = self.poll();
            self.inner.add(next)?;
        }
        Ok(())
    }
    pub fn emitSafeRecords(&mut self) -> io::Result<()> {
        self.emit_records(false)
    }
    fn stop_waiting(&mut self) -> io::Result<()> {
        self.emit_records(true)?;
        self.most_upstream = Some(Self::BEFORE_MOST_UPSTREAM_LOC);
        Ok(())
    }
}
impl<W: VariantContextWriter> VariantContextWriter for SortingVariantContextWriterBase<W> {
    fn writeHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.inner.writeHeader(header)
    }
    fn close(&mut self) -> io::Result<()> {
        self.stop_waiting()?;
        if self.take_ownership {
            self.inner.close()?;
        }
        Ok(())
    }
    fn checkError(&self) -> bool {
        false
    }
    fn add(&mut self, vc: VariantContext) -> io::Result<()> {
        if let Some(first) = self.queue.first() {
            if first.getContig() != vc.getContig() {
                if self.finished.contains(vc.getContig()) {
                    return Err(argument(format!(
                        "Added a record at {}:{}, but already finished with chromosome{}",
                        vc.getContig(),
                        vc.getStart(),
                        vc.getContig()
                    )));
                }
                self.finished.insert(first.getContig().to_owned());
                self.stop_waiting()?;
            }
        }
        self.noteCurrentRecord(&vc)?;
        self.offer(vc);
        self.emitSafeRecords()
    }
    fn setHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.inner.setHeader(header)
    }
}
impl<W> fmt::Display for SortingVariantContextWriterBase<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("htsjdk.variant.variantcontext.writer.SortingVariantContextWriterBase")
    }
}
