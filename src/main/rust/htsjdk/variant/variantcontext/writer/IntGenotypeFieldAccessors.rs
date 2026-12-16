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

//! Integer fields used by VCF and BCF encoders.
//!
//! AD and PL borrow the genotype's stored arrays. Scalar DP and GQ results
//! own their one-element arrays so later calls cannot invalidate the values.
#![allow(non_snake_case)]

use super::super::Genotype;
use crate::htsjdk::variant::vcf::VCFConstants as C;
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default)]
pub struct IntGenotypeFieldAccessors;

impl IntGenotypeFieldAccessors {
    pub const fn new() -> Self {
        Self
    }

    pub fn getAccessor(&self, field: &str) -> Option<&'static dyn Accessor> {
        match field {
            C::DEPTH_KEY => Some(&DPAccessor),
            C::GENOTYPE_ALLELE_DEPTHS => Some(&ADAccessor),
            C::GENOTYPE_PL_KEY => Some(&PLAccessor),
            C::GENOTYPE_QUALITY_KEY => Some(&GQAccessor),
            _ => None,
        }
    }
}

pub trait Accessor: Sync {
    fn getValues<'a>(&self, g: &'a Genotype) -> Option<Cow<'a, [i32]>>;

    fn getSize(&self, g: &Genotype) -> i32 {
        self.getValues(g).map_or(0, |values| values.len() as i32)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DPAccessor;
#[derive(Clone, Copy, Debug, Default)]
pub struct GQAccessor;
#[derive(Clone, Copy, Debug, Default)]
pub struct ADAccessor;
#[derive(Clone, Copy, Debug, Default)]
pub struct PLAccessor;

impl DPAccessor {
    pub fn getValue(&self, g: &Genotype) -> i32 {
        g.getDP()
    }
}

impl GQAccessor {
    pub fn getValue(&self, g: &Genotype) -> i32 {
        g.getGQ().min(C::MAX_GENOTYPE_QUAL)
    }
}

macro_rules! scalar {
    ($accessor:ty) => {
        impl Accessor for $accessor {
            fn getValues<'a>(&self, g: &'a Genotype) -> Option<Cow<'a, [i32]>> {
                let value = self.getValue(g);
                (value != -1).then(|| Cow::Owned(vec![value]))
            }

            fn getSize(&self, g: &Genotype) -> i32 {
                i32::from(self.getValue(g) != -1)
            }
        }
    };
}
scalar!(DPAccessor);
scalar!(GQAccessor);

impl Accessor for ADAccessor {
    fn getValues<'a>(&self, g: &'a Genotype) -> Option<Cow<'a, [i32]>> {
        g.getAD().map(Cow::Borrowed)
    }
}
impl Accessor for PLAccessor {
    fn getValues<'a>(&self, g: &'a Genotype) -> Option<Cow<'a, [i32]>> {
        g.getPL().map(Cow::Borrowed)
    }
}
