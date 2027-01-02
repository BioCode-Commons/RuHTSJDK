/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! Provenance shared by a record and its shallow copies.
#![allow(non_snake_case)]

use super::{BAMFileSpan, SAMFileSpan};
use std::{any::Any, sync::Arc};

/// A reader handle is opaque to a record. A caller can downcast it back to
/// its concrete native reader type. File spans are type checked at creation.
#[derive(Debug, Clone, Default)]
pub struct SAMFileSource {
    reader: Option<Arc<dyn Any + Send + Sync>>,
    span: Option<Arc<dyn Any + Send + Sync>>,
}

impl SAMFileSource {
    pub fn new(
        reader: Option<Arc<dyn Any + Send + Sync>>,
        filePointer: Option<BAMFileSpan>,
    ) -> Self {
        Self::withSpan(reader, filePointer.map(Arc::new))
    }

    pub(crate) fn withSpan<S: SAMFileSpan + Send + Sync + 'static>(
        reader: Option<Arc<dyn Any + Send + Sync>>,
        filePointer: Option<Arc<S>>,
    ) -> Self {
        Self {
            reader,
            span: filePointer.map(|p| p as Arc<dyn Any + Send + Sync>),
        }
    }

    pub fn getReader(&self) -> Option<&(dyn Any + Send + Sync)> {
        self.reader.as_deref()
    }

    /// The file pointer for a BAM source. Other formats can use getSpan.
    pub fn getFilePointer(&self) -> Option<&BAMFileSpan> {
        self.getSpan()
    }

    pub fn getSpan<S: SAMFileSpan + 'static>(&self) -> Option<&S> {
        self.span.as_deref()?.downcast_ref()
    }
}
