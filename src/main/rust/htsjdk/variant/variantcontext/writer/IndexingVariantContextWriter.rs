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
use super::super::{VariantContext, VariantContextError};
use crate::htsjdk::{
    samtools::{
        util::{file_uri, BlockCompressedOutputStream, LocationAware, RuntimeIOException},
        SAMSequenceDictionary,
    },
    tribble::index::{DynamicIndexCreator, Index, IndexBalanceApproach, IndexCreator},
};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

pub struct IndexingVariantContextWriter<W, I = DynamicIndexCreator> {
    name: String,
    location: Option<PathBuf>,
    implicit_path: bool,
    dictionary: Option<SAMSequenceDictionary>,
    output: Option<W>,
    position: i64,
    offset: Option<fn(&W) -> i64>,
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
            let path = location.unwrap_or_else(|| Path::new(""));
            Some(DynamicIndexCreator::new(
                path,
                IndexBalanceApproach::FOR_SEEK_TIME,
            ))
        } else {
            None
        };
        Ok(
            Self::withIndexCreator(name, location, output, refDict, index)
                .withImplicitIndexPath(location.is_none()),
        )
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
            implicit_path: false,
            dictionary: refDict,
            output: Some(output),
            position: 0,
            offset: None,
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
            Some(path) => file_uri(path),
            None => Ok(streamDescription
                .unwrap_or(Self::DEFAULT_READER_NAME)
                .to_owned()),
        }
    }
    pub(super) fn withImplicitIndexPath(mut self, missing: bool) -> Self {
        self.implicit_path = missing;
        self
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
        match (&self.output, self.offset) {
            (Some(output), Some(position)) => position(output),
            _ => self.position,
        }
    }
    pub fn add(&mut self, vc: &VariantContext) -> io::Result<()> {
        self.addFeature(vc)
    }
    pub(super) fn has_index(&self) -> bool {
        self.index.is_some()
    }
    pub(super) fn addFeature(
        &mut self,
        feature: &dyn crate::htsjdk::tribble::Feature,
    ) -> io::Result<()> {
        let position = self.getPosition();
        if let Some(index) = &mut self.index {
            index.addFeature(feature, position)?;
        }
        Ok(())
    }
    pub fn close(&mut self) -> io::Result<()> {
        if let Err(e) = self.finish_output() {
            return Err(self.close_error(e));
        }
        if let Some(index) = self.index.as_mut() {
            // Java passes the dictionary after closing the stream, before
            // finalizing the index or resolving its destination. A null
            // dictionary in a Tribble creator is an unchecked exception.
            if let Some(dict) = &self.dictionary {
                index.setIndexSequenceDictionary(dict);
            } else if index.requiresIndexSequenceDictionary() {
                return Err(io::Error::other(VariantContextError::null(
                    r#"Cannot invoke "htsjdk.samtools.SAMSequenceDictionary.getSequences()" because "dict" is null"#,
                )));
            }
        }
        self.finish_index()
    }
    fn close_error(&self, e: io::Error) -> io::Error {
        io::Error::other(RuntimeIOException::withMessageAndCause(
            format!("Unable to close index for {}", self.name),
            e,
        ))
    }
    fn finish_output(&mut self) -> io::Result<()> {
        if let Some(output) = self.output.as_mut() {
            (self.finish)(output)?;
            if let Some(offset) = self.offset {
                self.position = offset(output);
            }
            self.output = None;
        }
        Ok(())
    }
    fn finish_index(&mut self) -> io::Result<()> {
        let Some(index) = self.index.as_mut() else {
            return Ok(());
        };
        // An implicit creator needs the feature path to construct its index.
        // An explicit creator can finish first, even for a stream destination.
        if self.implicit_path {
            return Err(io::Error::other(VariantContextError::null(
                r#"Cannot invoke "java.nio.file.Path.toAbsolutePath()" because "featurePath" is null"#,
            )));
        }
        let built = index.finalizeIndex(self.position).map_err(|e| {
            if let Some(arg) = e
                .get_ref()
                .and_then(|cause| cause.downcast_ref::<crate::htsjdk::utils::ValidationError>())
            {
                io::Error::other(VariantContextError::argument(arg.to_string()))
            } else {
                self.close_error(e)
            }
        })?;
        let path = self.location.as_deref().ok_or_else(|| {
            io::Error::other(VariantContextError::null(
                r#"Cannot invoke "java.nio.file.Path.getFileSystem()" because "path" is null"#,
            ))
        })?;
        built
            .writeBasedOnFeaturePath(path)
            .map_err(|e| self.close_error(e))?;
        self.index = None;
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
        self.offset = Some(W::getPosition);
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
