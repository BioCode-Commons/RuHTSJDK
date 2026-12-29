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

//! Deferred genotype decoding with typed input and precomputed sample metadata.
#![allow(non_snake_case)]

use super::{Genotype, GenotypesContext, GenotypesContextError};
use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::Arc,
};

/// Return fully resolved records and both lookup caches in one parse.
pub trait LazyParser<D> {
    fn parse(&self, data: &D) -> Result<LazyData, GenotypesContextError>;
}
impl<D, F> LazyParser<D> for F
where
    F: Fn(&D) -> Result<LazyData, GenotypesContextError>,
{
    fn parse(&self, data: &D) -> Result<LazyData, GenotypesContextError> {
        self(data)
    }
}

#[derive(Debug)]
pub struct LazyData {
    pub genotypes: Vec<Arc<Genotype>>,
    pub sampleNameToOffset: HashMap<String, i32>,
    pub sampleNamesInOrder: Vec<String>,
    // Takes the place of both lookups if they are the same for many records.
    pub(super) shared: Option<SharedLookup>,
    pub(super) aligned: bool,
}
pub(crate) type SharedLookup = (Arc<HashMap<String, i32>>, Arc<Vec<Option<String>>>);
impl LazyData {
    /// The names of the genotypes are different and mapped to their positions.
    pub(crate) fn withSharedLookup(genotypes: Vec<Arc<Genotype>>, lookup: SharedLookup) -> Self {
        Self {
            genotypes,
            sampleNameToOffset: HashMap::new(),
            sampleNamesInOrder: Vec::new(),
            shared: Some(lookup),
            aligned: true,
        }
    }
    pub fn new(
        genotypes: Vec<Arc<Genotype>>,
        sampleNamesInOrder: Vec<String>,
        sampleNameToOffset: HashMap<String, i32>,
    ) -> Self {
        Self {
            genotypes,
            sampleNameToOffset,
            sampleNamesInOrder,
            shared: None,
            aligned: false,
        }
    }
}

/// This wrapper exposes the complete GenotypesContext interface by dereference.
/// Size and emptiness are known before any parsing. A failed parser leaves
/// the raw data in place for the next attempt.
#[derive(Debug)]
pub struct LazyGenotypesContext(GenotypesContext);
impl LazyGenotypesContext {
    pub fn new<D, P>(parser: P, unparsedGenotypeData: D, nUnparsedGenotypes: i32) -> Self
    where
        D: Send + Sync + 'static,
        P: LazyParser<D> + Send + 'static,
    {
        let data = Arc::new(unparsedGenotypeData);
        let source = data.clone();
        Self(GenotypesContext::deferred(
            data,
            nUnparsedGenotypes,
            move || parser.parse(&source),
        ))
    }
    pub fn intoContext(self) -> GenotypesContext {
        self.0
    }
}
impl Deref for LazyGenotypesContext {
    type Target = GenotypesContext;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl DerefMut for LazyGenotypesContext {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
