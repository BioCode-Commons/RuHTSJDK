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

//! Shared stream and index lifecycle for VCF and BCF writers.
//!
//! Ordinary writers count bytes. A location-aware sink can instead supply
//! virtual offsets and its own close action. The index is finalized only
//! after the sink has completed its final data block.
#![allow(non_snake_case)]
use super::super::VariantContext;
use crate::htsjdk::{
    samtools::{
        util::{BlockCompressedOutputStream, LocationAware, RuntimeIOException},
        SAMSequenceDictionary,
    },
    tribble::{
        index::{DynamicIndexCreator, Index, IndexBalanceApproach, IndexCreator},
        Feature,
    },
};
use crate::throwable::is_io_exception;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

/// How to ask a sink with blocks for positions. The pool can still be compressing the last
/// blocks, see [`BlockCompressedOutputStream`]. An index creator therefore gets marks, and
/// file pointers in their place when the sink is complete.
struct Blocks<W> {
    position: fn(&W) -> i64,
    mark: fn(&W) -> i64,
    resolve: fn(&W, i64) -> i64,
    settle: fn(&mut W) -> io::Result<()>,
}

pub struct IndexingVariantContextWriter<W, I = DynamicIndexCreator> {
    name: String,
    location: Option<PathBuf>,
    dictionary: Option<SAMSequenceDictionary>,
    output: Option<W>,
    position: i64,
    blocks: Option<Blocks<W>>,
    finish: fn(&mut W) -> io::Result<()>,
    error: Option<fn(&W) -> bool>,
    index: Option<I>,
}

impl<W: Write> IndexingVariantContextWriter<W> {
    pub fn new(
        name: impl Into<String>,
        location: Option<&Path>,
        output: W,
        refDict: Option<SAMSequenceDictionary>,
        enableOnTheFlyIndexing: bool,
    ) -> io::Result<Self> {
        let index = if enableOnTheFlyIndexing {
            let path = location.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "An index requires an output path",
                )
            })?;
            Some(DynamicIndexCreator::new(
                path,
                IndexBalanceApproach::FOR_SEEK_TIME,
            ))
        } else {
            None
        };
        Ok(Self::withIndexCreator(
            name, location, output, refDict, index,
        ))
    }
}
impl<W: Write, I: IndexCreator> IndexingVariantContextWriter<W, I> {
    pub const DEFAULT_READER_NAME: &'static str = "Reader Name";
    pub fn withIndexCreator(
        name: impl Into<String>,
        location: Option<&Path>,
        output: W,
        refDict: Option<SAMSequenceDictionary>,
        index: Option<I>,
    ) -> Self {
        Self {
            name: name.into(),
            location: location.map(Path::to_owned),
            dictionary: refDict,
            output: Some(output),
            position: 0,
            blocks: None,
            finish: W::flush,
            error: None,
            index,
        }
    }
    pub fn writerName(
        location: Option<&Path>,
        streamDescription: Option<&str>,
    ) -> io::Result<String> {
        match location {
            Some(path) => Ok(crate::htsjdk::samtools::util::IOUtil::displayUri(path)),
            None => Ok(streamDescription
                .unwrap_or(Self::DEFAULT_READER_NAME)
                .to_owned()),
        }
    }
    pub fn withCloseAction(mut self, close: fn(&mut W) -> io::Result<()>) -> Self {
        self.finish = close;
        self
    }
    pub fn withErrorCheck(mut self, check: fn(&W) -> bool) -> Self {
        self.error = Some(check);
        self
    }
    pub fn checkError(&self) -> bool {
        self.output
            .as_ref()
            .is_some_and(|output| self.error.is_some_and(|check| check(output)))
    }
    pub fn getOutputStream(&mut self) -> &mut Self {
        self
    }
    pub fn getStreamName(&self) -> &str {
        &self.name
    }
    pub fn getRefDict(&self) -> Option<&SAMSequenceDictionary> {
        self.dictionary.as_ref()
    }
    pub fn getPosition(&self) -> i64 {
        match (&self.output, &self.blocks) {
            (Some(output), Some(blocks)) => (blocks.position)(output),
            _ => self.position,
        }
    }
    pub(super) fn has_index(&self) -> bool {
        self.index.is_some()
    }
    pub fn add(&mut self, vc: &VariantContext) -> io::Result<()> {
        self.addFeature(vc)
    }
    /// `add` for a record in another form.
    pub(super) fn addFeature(&mut self, feature: &dyn Feature) -> io::Result<()> {
        let Some(index) = &mut self.index else {
            return Ok(());
        };
        match (&self.output, &self.blocks) {
            (Some(output), Some(blocks)) => {
                let locate = |mark| (blocks.resolve)(output, mark);
                index.addFeatureAt(feature, (blocks.mark)(output), &locate)
            }
            _ => index.addFeature(feature, self.position),
        }
    }
    /// Report a failed write of a block that HTSJDK would have reported by now.
    pub(super) fn settle(&mut self) -> io::Result<()> {
        match (&mut self.output, &self.blocks) {
            (Some(output), Some(blocks)) => (blocks.settle)(output),
            _ => Ok(()),
        }
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.finish_stream().map_err(|e| {
            if !is_io_exception(&e) {
                return e;
            }
            io::Error::other(RuntimeIOException::withMessageAndCause(
                format!("Unable to close index for {}", self.name),
                e,
            ))
        })
    }
    fn finish_stream(&mut self) -> io::Result<()> {
        if let Some(output) = self.output.as_mut() {
            (self.finish)(output)?;
            if let Some(blocks) = &self.blocks {
                self.position = (blocks.position)(output);
                if let Some(index) = &mut self.index {
                    index.relocate(&|mark| (blocks.resolve)(output, mark));
                }
            }
            self.output = None;
        }
        if let Some(index) = self.index.as_mut() {
            let path = self.location.as_deref().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "An index requires an output path",
                )
            })?;
            if let Some(dict) = &self.dictionary {
                index.setIndexSequenceDictionary(dict);
            }
            index
                .finalizeIndex(self.position)?
                .writeBasedOnFeaturePath(path)?;
            self.index = None;
        }
        Ok(())
    }
    fn output(&mut self) -> io::Result<&mut W> {
        self.output
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))
    }
}
impl<W: Write + LocationAware, I: IndexCreator> IndexingVariantContextWriter<W, I> {
    pub fn withLocationAwareOutput(mut self) -> Self {
        self.blocks = Some(Blocks {
            position: W::getPosition,
            mark: W::mark,
            resolve: W::resolve,
            settle: W::settle,
        });
        if let Some(output) = self.output.as_mut().filter(|_| self.index.is_some()) {
            output.count_marks();
        }
        self
    }
}
impl<I: IndexCreator> IndexingVariantContextWriter<BlockCompressedOutputStream<'_>, I> {
    pub fn withBgzfOutput(self) -> Self {
        self.withLocationAwareOutput()
            .withCloseAction(BlockCompressedOutputStream::close)
    }
}
impl<W: Write, I: IndexCreator> LocationAware for IndexingVariantContextWriter<W, I> {
    fn getPosition(&self) -> i64 {
        Self::getPosition(self)
    }
}
impl<W: Write, I: IndexCreator> Write for IndexingVariantContextWriter<W, I> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.output()?.write(bytes)?;
        self.position = self.position.wrapping_add(n as i64);
        Ok(n)
    }
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        // PositionalOutputStream counts the requested length before forwarding.
        self.position = self.position.wrapping_add(bytes.len() as i64);
        self.output()?.write_all(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.output()?.flush()
    }
}
