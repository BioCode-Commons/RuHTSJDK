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

//! Predicates run in list order. Both modes accept an empty list.
#![allow(non_snake_case)]
use super::{
    super::{VariantContext, VariantContextError},
    VariantContextFilter,
};
use std::ops::{Deref, DerefMut};

pub struct CompoundFilter<'a> {
    requireAll: bool,
    filters: Vec<Box<dyn VariantContextFilter + 'a>>,
}
impl<'a> CompoundFilter<'a> {
    pub fn new(requireAll: bool) -> Self {
        Self {
            requireAll,
            filters: Vec::new(),
        }
    }
    pub fn add(&mut self, filter: impl VariantContextFilter + 'a) -> bool {
        self.filters.push(Box::new(filter));
        true
    }
    pub fn size(&self) -> i32 {
        self.filters.len() as i32
    }
    pub fn isEmpty(&self) -> bool {
        self.filters.is_empty()
    }
}
impl<'a> Deref for CompoundFilter<'a> {
    type Target = Vec<Box<dyn VariantContextFilter + 'a>>;
    fn deref(&self) -> &Self::Target {
        &self.filters
    }
}
impl DerefMut for CompoundFilter<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.filters
    }
}
impl VariantContextFilter for CompoundFilter<'_> {
    fn test(&self, variantContext: &VariantContext) -> Result<bool, VariantContextError> {
        for filter in &self.filters {
            if filter.test(variantContext)? != self.requireAll {
                return Ok(!self.requireAll);
            }
        }
        Ok(self.requireAll || self.isEmpty())
    }
}
