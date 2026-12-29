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
//! The queue hands out variants of equal start in the order of Java's
//! PriorityBlockingQueue.
#![allow(non_snake_case)]
use super::{
    super::{VariantContext, VariantContextError},
    VariantContextWriter,
};
use crate::htsjdk::variant::vcf::VCFHeader;
use java_behavior::priority_queue::{JavaComparator, JavaPriorityBlockingQueue};
use std::{collections::HashSet, convert::Infallible, fmt, io};

pub struct SortingVariantContextWriterBase<W> {
    inner: W,
    queue: JavaPriorityBlockingQueue<VariantContext, VariantContextComparator>,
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
struct VariantContextComparator;
impl JavaComparator<VariantContext> for VariantContextComparator {
    type Error = Infallible;
    fn compare(&mut self, a: &VariantContext, b: &VariantContext) -> Result<i32, Infallible> {
        Ok(a.getStart().wrapping_sub(b.getStart()))
    }
}
impl<W: VariantContextWriter> SortingVariantContextWriterBase<W> {
    pub const BEFORE_MOST_UPSTREAM_LOC: i32 = 0;
    pub fn new(inner: W) -> Self {
        Self::withOwnership(inner, false)
    }
    pub fn withOwnership(inner: W, takeOwnershipOfInner: bool) -> Self {
        Self {
            inner,
            queue: JavaPriorityBlockingQueue::new(VariantContextComparator),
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
    fn emit_records(&mut self, force: bool) -> io::Result<()> {
        while let Some(first) = self.queue.peek() {
            if !force
                && self
                    .most_upstream
                    .is_some_and(|limit| first.getStart() > limit)
            {
                break;
            }
            let Ok(next) = self.queue.poll();
            if let Some(next) = next {
                self.inner.add(next)?;
            }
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
    /// The records that still wait for their turn stay in memory.
    fn settle(&mut self) -> io::Result<()> {
        self.inner.settle()
    }
    fn add(&mut self, vc: VariantContext) -> io::Result<()> {
        if let Some(first) = self.queue.peek() {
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
        let Ok(()) = self.queue.offer(vc);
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
