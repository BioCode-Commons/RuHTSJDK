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

//! Select records with sample GQ at least the requested threshold.
#![allow(non_snake_case)]
use super::{
    super::{VariantContext, VariantContextError},
    variant_context_filter::select,
    VariantContextFilter,
};
#[derive(Clone, Debug)]
pub struct GenotypeQualityFilter {
    sample: Option<String>,
    gqThreshold: i32,
}
impl GenotypeQualityFilter {
    pub fn new(gqThreshold: i32) -> Self {
        Self {
            sample: None,
            gqThreshold,
        }
    }
    pub fn withSample<'a>(gqThreshold: i32, sample: impl Into<Option<&'a str>>) -> Self {
        Self {
            sample: sample.into().map(str::to_owned),
            gqThreshold,
        }
    }
}
impl VariantContextFilter for GenotypeQualityFilter {
    fn test(&self, variantContext: &VariantContext) -> Result<bool, VariantContextError> {
        Ok(select(variantContext, self.sample.as_deref())?.getGQ() >= self.gqThreshold)
    }
}
