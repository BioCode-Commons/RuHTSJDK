/*
 * The MIT License
 *
 * Copyright (c) 2015 The Broad Institute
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

//! Eagerly find the first passing variant. An error during the next
//! lookahead leaves the previous successful value pending for a retry.
#![allow(non_snake_case)]
use super::{
    super::{VariantContext, VariantContextError as Error},
    VariantContextFilter,
};
use crate::htsjdk::{
    samtools::util::{CloseableIterator, IteratorError},
    variant::vcf::VCFCodecError,
};
use std::io;

type Pull<I> = fn(&mut I) -> Result<Option<VariantContext>, Error>;
pub struct FilteringVariantContextIterator<I, F> {
    source: I,
    pull: Pull<I>,
    close_source: fn(&mut I),
    filter: F,
    pending: Option<VariantContext>,
}

impl<I: Iterator<Item = VariantContext>, F: VariantContextFilter>
    FilteringVariantContextIterator<I, F>
{
    pub fn new(source: I, filter: F) -> Result<Self, Error> {
        Self::wrap(source, filter, |source| Ok(source.next()), |_| {})
    }
}

impl<I: CloseableIterator<Item = VariantContext>, F: VariantContextFilter>
    FilteringVariantContextIterator<I, F>
{
    pub fn fromCloseable(source: I, filter: F) -> Result<Self, Error> {
        Self::wrap(
            source,
            filter,
            |source| {
                Ok(if source.hasNext() {
                    source.next()
                } else {
                    None
                })
            },
            I::close,
        )
    }
}

impl<I: CloseableIterator<Item = io::Result<VariantContext>>, F: VariantContextFilter>
    FilteringVariantContextIterator<I, F>
{
    /// Closeable Tribble iterators expose read errors as part of each item.
    pub fn fromReader(source: I, filter: F) -> Result<Self, Error> {
        Self::wrap(
            source,
            filter,
            |source| {
                if !source.hasNext() {
                    return Ok(None);
                }
                source.next().transpose().map_err(|e| {
                    if let Some(codec) = e
                        .get_ref()
                        .and_then(|cause| cause.downcast_ref::<VCFCodecError>())
                    {
                        if let Some(message) = codec.getMessage() {
                            return Error::new(codec.className(), message);
                        }
                        return Error::without_message(codec.className());
                    }
                    Error::new("java.io.IOException", e.to_string())
                })
            },
            I::close,
        )
    }
}

impl<I, F: VariantContextFilter> FilteringVariantContextIterator<I, F> {
    fn wrap(source: I, filter: F, pull: Pull<I>, close_source: fn(&mut I)) -> Result<Self, Error> {
        let mut iterator = Self {
            source,
            pull,
            close_source,
            filter,
            pending: None,
        };
        iterator.pending = iterator.get_next()?;
        Ok(iterator)
    }
    fn get_next(&mut self) -> Result<Option<VariantContext>, Error> {
        while let Some(vc) = (self.pull)(&mut self.source)? {
            if self.filter.test(&vc)? {
                return Ok(Some(vc));
            }
        }
        Ok(None)
    }
    pub fn close(&mut self) {
        (self.close_source)(&mut self.source);
    }
    pub fn hasNext(&self) -> bool {
        self.pending.is_some()
    }
    pub fn nextOrError(&mut self) -> Result<VariantContext, Error> {
        if self.pending.is_none() {
            return Err(Error::new(
                "java.util.NoSuchElementException",
                "Iterator has no more elements.",
            ));
        }
        let next = self.get_next()?;
        Ok(std::mem::replace(&mut self.pending, next).expect("lookahead was present"))
    }
    pub fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "Remove() not supported by FilteringVariantContextIterator",
        )))
    }
    pub fn iterator(&mut self) -> &mut Self {
        self
    }
}
impl<I, F: VariantContextFilter> Iterator for FilteringVariantContextIterator<I, F> {
    type Item = Result<VariantContext, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        self.pending.is_some().then(|| self.nextOrError())
    }
}
impl<I, F: VariantContextFilter> CloseableIterator for FilteringVariantContextIterator<I, F> {
    fn hasNext(&mut self) -> bool {
        self.pending.is_some()
    }
    fn close(&mut self) {
        Self::close(self)
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Self::remove(self)
    }
}
