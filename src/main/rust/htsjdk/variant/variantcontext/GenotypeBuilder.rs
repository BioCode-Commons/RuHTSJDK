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

//! Construction and reuse of genotypes, including the distinction between
//! shared and shallow-copied extended attributes.
#![allow(non_snake_case)]
use super::{
    Allele, FastGenotype, Genotype, GenotypeError, GenotypeLikelihoods, VariantAttribute,
    VariantAttributes,
};
use crate::htsjdk::{tribble::util::ParsingUtils, variant::vcf::VCFConstants};
use std::sync::{Arc, OnceLock, RwLock};

#[derive(Debug)]
pub struct GenotypeBuilder {
    template: FastGenotype,
    initial_attribute_map_size: i32,
}

impl Default for GenotypeBuilder {
    fn default() -> Self {
        Self::new()
    }
}
impl GenotypeBuilder {
    pub fn create(sampleName: impl Into<String>, alleles: impl Into<Vec<Allele>>) -> Genotype {
        Self::withAlleles(sampleName, alleles).make()
    }
    pub fn createWithAttributes(
        sampleName: impl Into<String>,
        alleles: impl Into<Vec<Allele>>,
        attributes: &VariantAttributes,
    ) -> Genotype {
        Self::withAlleles(sampleName, alleles)
            .attributes(attributes)
            .expect("default capacity is valid")
            .make()
    }
    pub fn createWithLikelihoods(
        sampleName: impl Into<String>,
        alleles: impl Into<Vec<Allele>>,
        gls: &[f64],
    ) -> Genotype {
        Self::withAlleles(sampleName, alleles)
            .PLFromLog10(gls)
            .make()
    }
    pub fn createMissing(
        sampleName: impl Into<String>,
        ploidy: i32,
    ) -> Result<Genotype, GenotypeError> {
        if ploidy < 0 {
            return Err(GenotypeError::IllegalArgument(format!(
                "List length = {ploidy}"
            )));
        }
        Ok(Self::create(
            sampleName,
            vec![Allele::NO_CALL; ploidy as usize],
        ))
    }
    pub fn new() -> Self {
        Self {
            template: FastGenotype::new(
                None,
                Vec::new(),
                false,
                -1,
                -1,
                None,
                None,
                None,
                VariantAttributes::new(),
            ),
            initial_attribute_map_size: 5,
        }
    }
    // One template per FORMAT column. Only immutable data is shared by calls.
    pub(crate) fn for_sample(&self, sample: Arc<str>) -> Self {
        let mut template = self.template.clone();
        template.sample = Some(sample);
        Self {
            template,
            initial_attribute_map_size: self.initial_attribute_map_size,
        }
    }
    /// Replace the allele list with immutable storage that other calls can reuse.
    pub fn shared_alleles(&mut self, alleles: Arc<[Allele]>) {
        self.template.alleles = alleles;
        self.template.kind = OnceLock::new();
    }
    /// Consume a single-use builder without cloning its template.
    pub fn into_genotype(self) -> Genotype {
        self.template
    }
    pub fn withName(sampleName: impl Into<String>) -> Self {
        let mut builder = Self::new();
        builder.name(sampleName);
        builder
    }
    pub fn withAlleles(sampleName: impl Into<String>, alleles: impl Into<Vec<Allele>>) -> Self {
        let mut builder = Self::withName(sampleName);
        builder.alleles(alleles);
        builder
    }
    /// Consuming equivalent of fromGenotype. A genotype may still share
    /// an attributes map with a builder or an earlier snapshot even when
    /// the outer object is owned. Keep the snapshot path in that case.
    pub fn fromOwnedGenotype(mut g: Genotype) -> Self {
        if let Some(shared) = &mut g.attributes {
            let Some(lock) = Arc::get_mut(shared) else {
                return Self::fromGenotype(&g);
            };
            if lock.get_mut().unwrap_or_else(|e| e.into_inner()).is_empty() {
                g.attributes = None;
            }
        }
        g.filters = g
            .filters
            .filter(|s| !s.is_empty() && s.as_ref() != VCFConstants::PASSES_FILTERS_v4);
        g.kind = OnceLock::new();
        Self {
            template: g,
            initial_attribute_map_size: 5,
        }
    }

    pub fn fromGenotype(g: &Genotype) -> Self {
        // A new builder has no existing attributes to merge. Move the
        // snapshot once instead of cloning it again into an empty map.
        Self::fromGenotypeWithAttributes(g, g.getExtendedAttributes())
    }

    /// Equivalent to copying a genotype and replacing all extended attributes.
    /// Share only the immutable fields. The supplied map becomes independent
    /// of both the original genotype and any builder that still holds it.
    pub fn fromGenotypeWithAttributes(g: &Genotype, attributes: VariantAttributes) -> Self {
        let template = FastGenotype {
            sample: g.sample.clone(),
            alleles: g.alleles.clone(),
            phased: g.phased,
            gq: g.gq,
            dp: g.dp,
            ad: g.ad.clone(),
            pl: g.pl.clone(),
            filters: g
                .filters
                .as_ref()
                .filter(|s| !s.is_empty() && s.as_ref() != VCFConstants::PASSES_FILTERS_v4)
                .cloned(),
            attributes: (!attributes.is_empty()).then(|| Arc::new(RwLock::new(attributes))),
            kind: OnceLock::new(),
        };
        Self {
            template,
            initial_attribute_map_size: 5,
        }
    }

    /// Replace primary fields and merge the supplied attributes. An existing
    /// attribute key survives when the copied genotype omits it.
    pub fn copy(&mut self, g: &Genotype) -> Result<&mut Self, GenotypeError> {
        self.template.sample = g.sample.clone();
        self.template.alleles = g.alleles.clone();
        self.template.kind = OnceLock::new();
        self.template.phased = g.phased;
        self.template.gq = g.gq;
        self.template.dp = g.dp;
        self.template.ad = g.ad.clone();
        self.template.pl = g.pl.clone();
        self.filter(g.getFilters());
        self.attributes(&g.getExtendedAttributes())
    }
    pub fn reset(&mut self, keepSampleName: bool) {
        let sample = if keepSampleName {
            self.template.sample.take()
        } else {
            None
        };
        self.template = Self::new().template;
        self.template.sample = sample;
    }
    /// A previously allocated extended map is shared by successive calls.
    /// Replacing an inline field in the builder leaves earlier records intact.
    pub fn make(&self) -> Genotype {
        self.template.clone()
    }
    pub fn makeWithShallowCopy(&self) -> Genotype {
        let mut result = self.make();
        result.alleles = Arc::from(self.template.getAlleles());
        result.ad = self.template.getAD().map(Arc::from);
        result.pl = self.template.getPL().map(Arc::from);
        result.attributes = self
            .template
            .attributes
            .as_ref()
            .map(|_| Arc::new(RwLock::new(self.template.getExtendedAttributes())));
        result
    }

    pub fn name(&mut self, sampleName: impl Into<String>) -> &mut Self {
        self.template.sample = Some(Arc::from(Into::<String>::into(sampleName)));
        self
    }
    pub fn nameOptional(&mut self, sampleName: Option<&str>) -> &mut Self {
        self.template.sample = sampleName.map(Arc::from);
        self
    }
    pub fn alleles(&mut self, alleles: impl Into<Vec<Allele>>) -> &mut Self {
        self.template.alleles = Arc::from(Into::<Vec<Allele>>::into(alleles));
        self.template.kind = OnceLock::new();
        self
    }
    pub fn allelesOptional(&mut self, alleles: Option<Vec<Allele>>) -> &mut Self {
        self.alleles(alleles.unwrap_or_default())
    }
    pub fn phased(&mut self, phased: bool) -> &mut Self {
        self.template.phased = phased;
        self
    }
    pub fn GQ(&mut self, GQ: i32) -> &mut Self {
        self.template.gq = GQ;
        self
    }
    pub fn log10PError(&mut self, pLog10Error: f64) -> &mut Self {
        // CommonInfo.NO_LOG10_PERROR
        if pLog10Error == 1.0 {
            return self.noGQ();
        }
        let value = pLog10Error * -10.0;
        let floor = value.floor();
        let rounded = if value - floor >= 0.5 {
            floor + 1.0
        } else {
            floor
        };
        self.GQ(rounded as i64 as i32)
    }
    pub fn noGQ(&mut self) -> &mut Self {
        self.GQ(-1)
    }
    pub fn noAD(&mut self) -> &mut Self {
        self.template.ad = None;
        self
    }
    pub fn noDP(&mut self) -> &mut Self {
        self.DP(-1)
    }
    pub fn noPL(&mut self) -> &mut Self {
        self.template.pl = None;
        self
    }
    pub fn DP(&mut self, DP: i32) -> &mut Self {
        self.template.dp = DP;
        self
    }
    pub fn AD(&mut self, AD: impl Into<Vec<i32>>) -> &mut Self {
        self.template.ad = Some(Arc::from(Into::<Vec<i32>>::into(AD)));
        self
    }
    pub fn PL(&mut self, PL: impl Into<Vec<i32>>) -> &mut Self {
        self.template.pl = Some(Arc::from(Into::<Vec<i32>>::into(PL)));
        self
    }
    /// Copy a projection directly into immutable storage. The input may
    /// be a prefix of a larger vector that must not escape into the call.
    #[inline]
    pub fn ADFromSlice(&mut self, values: &[i32]) -> &mut Self {
        self.template.ad = Some(Arc::from(values));
        self
    }
    #[inline]
    pub fn PLFromSlice(&mut self, values: &[i32]) -> &mut Self {
        self.template.pl = Some(Arc::from(values));
        self
    }
    pub fn PLFromLog10(&mut self, GLs: &[f64]) -> &mut Self {
        self.template.pl = GenotypeLikelihoods::fromLog10Likelihoods(GLs)
            .getAsPLs()
            .expect("log10 vector is present")
            .map(Arc::from);
        self
    }
    pub fn attributes(
        &mut self,
        attributes: &VariantAttributes,
    ) -> Result<&mut Self, GenotypeError> {
        if !attributes.is_empty() {
            self.attribute_map()?
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .extend(attributes.clone());
        }
        Ok(self)
    }
    pub fn noAttributes(&mut self) -> &mut Self {
        self.template.attributes = None;
        self
    }

    fn attribute_map(&mut self) -> Result<&RwLock<VariantAttributes>, GenotypeError> {
        let capacity = self.initial_attribute_map_size;
        if self.template.attributes.is_none() && capacity < 0 {
            return Err(GenotypeError::IllegalArgument(format!(
                "Illegal initial capacity: {capacity}"
            )));
        }
        // HashMap's Java capacity hint does not reserve the whole backing
        // table during construction. Limit the eager Rust allocation.
        Ok(self.template.attributes.get_or_insert_with(|| {
            Arc::new(RwLock::new(VariantAttributes::with_capacity(
                capacity.min(1024) as usize,
            )))
        }))
    }
    pub fn attribute(
        &mut self,
        key: impl Into<String>,
        value: impl Into<VariantAttribute>,
    ) -> Result<&mut Self, GenotypeError> {
        let (key, value) = (key.into(), value.into());
        self.attribute_map()?
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, value);
        Ok(self)
    }
    /// Both the Java list and varargs forms sort multiple filter names
    /// in UTF-16 code unit order, preserving duplicates.
    pub fn filters<S: AsRef<str>>(&mut self, filters: impl IntoIterator<Item = S>) -> &mut Self {
        let names: Vec<_> = filters.into_iter().map(|f| f.as_ref().to_owned()).collect();
        let joined = ParsingUtils::sortList(&names).join(";");
        self.filter(joined.as_str())
    }
    pub fn filter<'a>(&mut self, filter: impl Into<Option<&'a str>>) -> &mut Self {
        self.template.filters = filter
            .into()
            .filter(|s| !s.is_empty() && *s != VCFConstants::PASSES_FILTERS_v4)
            .map(Arc::from);
        self
    }
    pub fn unfiltered(&mut self) -> &mut Self {
        self.filter(None)
    }
    pub fn maxAttributes(&mut self, i: i32) -> &mut Self {
        self.initial_attribute_map_size = i;
        self
    }
}
