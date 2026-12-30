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

//! Concrete genotype storage shared by the builder and the Genotype API.
//! Alleles and inline arrays are read-only. An existing extended attribute
//! map is shared with the builder unless a shallow copy was requested.
#![allow(non_snake_case)]
use super::{
    Allele, GenotypeError, GenotypeType, VariantAttribute, VariantAttributes, VariantContextError,
};
use std::sync::{Arc, OnceLock, RwLock, RwLockWriteGuard};

#[derive(Clone, Debug)]
pub struct FastGenotype {
    pub(super) sample: Option<Arc<str>>,
    pub(super) alleles: Arc<[Allele]>,
    pub(super) phased: bool,
    pub(super) gq: i32,
    pub(super) dp: i32,
    pub(super) ad: Option<Arc<[i32]>>,
    pub(super) pl: Option<Arc<[i32]>>,
    pub(super) filters: Option<Arc<str>>,
    pub(super) attributes: Option<Arc<RwLock<VariantAttributes>>>,
    pub(super) kind: OnceLock<GenotypeType>,
}

/// A retained handle to the map exposed by Java's Genotype.getExtendedAttributes().
/// Each operation holds a short read or write lock. A missing builder map
/// represents Java's unmodifiable empty instance, even across clones.
#[derive(Clone, Debug)]
pub struct ExtendedAttributesView(Option<Arc<RwLock<VariantAttributes>>>);

impl ExtendedAttributesView {
    fn write(&self) -> Result<RwLockWriteGuard<'_, VariantAttributes>, VariantContextError> {
        let map = self.0.as_ref().ok_or_else(|| {
            VariantContextError::without_message("java.lang.UnsupportedOperationException")
        })?;
        Ok(map.write().unwrap_or_else(|e| e.into_inner()))
    }

    /// Check reference identity rather than equality of the current contents.
    pub fn isSameMap(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    pub fn size(&self) -> usize {
        self.0
            .as_ref()
            .map_or(0, |map| map.read().unwrap_or_else(|e| e.into_inner()).len())
    }

    pub fn isEmpty(&self) -> bool {
        self.size() == 0
    }

    pub fn containsKey(&self, key: &str) -> bool {
        self.0.as_ref().is_some_and(|map| {
            map.read()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(key)
        })
    }

    /// None denotes an absent key. Some(VariantAttribute::Null) denotes
    /// a present key whose value is the Java null object.
    pub fn get(&self, key: &str) -> Option<VariantAttribute> {
        self.0
            .as_ref()?
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    /// Return the previous value if the key was present.
    pub fn put(
        &self,
        key: impl Into<String>,
        value: impl Into<VariantAttribute>,
    ) -> Result<Option<VariantAttribute>, VariantContextError> {
        let (key, value) = (key.into(), value.into());
        Ok(self.write()?.insert(key, value))
    }

    pub fn remove(&self, key: &str) -> Result<Option<VariantAttribute>, VariantContextError> {
        Ok(self.write()?.remove(key))
    }

    pub fn clear(&self) -> Result<(), VariantContextError> {
        self.write()?.clear();
        Ok(())
    }

    /// Obtain an owned copy for iteration without holding a lock.
    pub fn snapshot(&self) -> VariantAttributes {
        self.0.as_ref().map_or_else(VariantAttributes::new, |map| {
            map.read().unwrap_or_else(|e| e.into_inner()).clone()
        })
    }
}

impl FastGenotype {
    // The reference defines this helper but does not invoke it when
    // constructing a genotype. Do not reject negative values on input.
    #[allow(dead_code)]
    fn validADorPLField(values: Option<&[i32]>) -> bool {
        values.is_none_or(|v| v.iter().all(|&n| n >= 0))
    }

    /// Counterpart of the protected constructor. Builders normally supply
    /// these fields and use the same storage for successive make calls.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sampleName: Option<String>,
        alleles: Vec<Allele>,
        isPhased: bool,
        GQ: i32,
        DP: i32,
        AD: Option<Vec<i32>>,
        PL: Option<Vec<i32>>,
        filters: Option<String>,
        extendedAttributes: VariantAttributes,
    ) -> Self {
        Self {
            sample: sampleName.map(Arc::from),
            alleles: alleles.into(),
            phased: isPhased,
            gq: GQ,
            dp: DP,
            ad: AD.map(Arc::from),
            pl: PL.map(Arc::from),
            filters: filters.filter(|s| !s.is_empty()).map(Arc::from),
            attributes: (!extendedAttributes.is_empty())
                .then(|| Arc::new(RwLock::new(extendedAttributes))),
            kind: OnceLock::new(),
        }
    }
    pub fn getAlleles(&self) -> &[Allele] {
        &self.alleles
    }
    pub fn getAllele(&self, index: i32) -> Result<&Allele, GenotypeError> {
        self.alleles.get(index as usize).ok_or_else(|| {
            GenotypeError::IndexOutOfBounds(format!(
                "Index {index} out of bounds for length {}",
                self.alleles.len()
            ))
        })
    }
    pub fn isPhased(&self) -> bool {
        self.phased
    }
    pub fn getDP(&self) -> i32 {
        self.dp
    }
    pub fn getGQ(&self) -> i32 {
        self.gq
    }
    pub fn getAD(&self) -> Option<&[i32]> {
        self.ad.as_deref()
    }
    pub fn getPL(&self) -> Option<&[i32]> {
        self.pl.as_deref()
    }

    /// Keep the Java map alive independently of the genotype or builder.
    /// An unset map is immutable. A cleared mutable map stays mutable.
    /// Do not use this view inside a withExtendedAttributes callback on the same map.
    pub fn getExtendedAttributesView(&self) -> ExtendedAttributesView {
        ExtendedAttributesView(self.attributes.clone())
    }

    /// Return a snapshot of all extended values. Subsequent calls observe
    /// changes made to the shared attribute map by the original builder.
    pub fn getExtendedAttributes(&self) -> VariantAttributes {
        self.withExtendedAttributes(Clone::clone)
    }
    /// Borrow the current map for a single read, without allocating a snapshot.
    /// Do not re-enter the map while the callback holds the shared lock.
    #[inline]
    pub fn withExtendedAttributes<R>(&self, read: impl FnOnce(&VariantAttributes) -> R) -> R {
        match &self.attributes {
            Some(shared) => read(&shared.read().unwrap_or_else(|e| e.into_inner())),
            None => read(&VariantAttributes::new()),
        }
    }
}

impl AsRef<[Allele]> for FastGenotype {
    fn as_ref(&self) -> &[Allele] {
        self.getAlleles()
    }
}
