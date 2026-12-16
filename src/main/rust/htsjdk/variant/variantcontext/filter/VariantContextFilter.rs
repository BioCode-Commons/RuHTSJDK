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

//! A variant predicate is fallible because sample lookup can trigger lazy
//! genotype decoding. A closure of the same signature also serves as a filter.
#![allow(non_snake_case)]
use super::super::{Genotype, VariantContext, VariantContextError as Error};

pub trait VariantContextFilter {
    fn test(&self, variantContext: &VariantContext) -> Result<bool, Error>;
}
impl<F: Fn(&VariantContext) -> Result<bool, Error>> VariantContextFilter for F {
    fn test(&self, variantContext: &VariantContext) -> Result<bool, Error> {
        self(variantContext)
    }
}

pub(super) fn select<'a>(
    vc: &'a VariantContext,
    sample: Option<&str>,
) -> Result<&'a Genotype, Error> {
    match sample {
        Some(name) => vc
            .getGenotype(name)?
            .map(AsRef::as_ref)
            .ok_or_else(|| Error::argument(format!("Cannot find sample requested: {name}"))),
        None => match vc.getGenotypeByIndex(0)? {
            Some(g) => Ok(g),
            None => Err(Error::argument(format!(
                "Cannot find any genotypes in VariantContext: {}",
                vc.toString()?
            ))),
        },
    }
}
