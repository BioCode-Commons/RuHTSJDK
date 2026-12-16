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

//! Ordered genotype collections, sample lookup and optional lazy decoding.
//! Arc handles retain Java's reference identity for contains, remove and
//! indexOf, which are independent of the biological sameGenotype comparison.
#![allow(non_snake_case, non_upper_case_globals)]

use super::{Genotype, LazyData};
use crate::htsjdk::samtools::util::JavaComparable;
use std::{
    any::Any,
    collections::{HashMap, HashSet},
    fmt,
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GenotypesContextError {
    IllegalArgument(String),
    IndexOutOfBounds(String),
    NullPointer(String),
    UnsupportedOperation(Option<String>),
    Decode {
        class: String,
        message: Option<String>,
    },
}
use GenotypesContextError as Error;
impl GenotypesContextError {
    pub fn className(&self) -> &str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::IndexOutOfBounds(_) => "java.lang.IndexOutOfBoundsException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::UnsupportedOperation(_) => "java.lang.UnsupportedOperationException",
            Self::Decode { class, .. } => class,
        }
    }
    pub fn getMessage(&self) -> Option<&str> {
        match self {
            Self::IllegalArgument(s) | Self::IndexOutOfBounds(s) | Self::NullPointer(s) => Some(s),
            Self::UnsupportedOperation(message) | Self::Decode { message, .. } => {
                message.as_deref()
            }
        }
    }
    fn bounds(i: i32, len: usize) -> Self {
        Self::IndexOutOfBounds(format!("Index {i} out of bounds for length {len}"))
    }
}
impl fmt::Display for GenotypesContextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or_else(|| self.className()))
    }
}
impl std::error::Error for GenotypesContextError {}

#[derive(Default)]
struct Offsets {
    named: HashMap<String, i32>,
    unnamed: Option<i32>,
}
impl Offsets {
    fn put(&mut self, key: Option<&str>, i: i32) {
        if let Some(name) = key {
            self.named.insert(name.to_owned(), i);
        } else {
            self.unnamed = Some(i);
        }
    }
    fn get(&self, key: Option<&str>) -> Option<i32> {
        match key {
            Some(name) => self.named.get(name).copied(),
            None => self.unnamed,
        }
    }
    fn remove(&mut self, key: Option<&str>) {
        if let Some(name) = key {
            self.named.remove(name);
        } else {
            self.unnamed = None;
        }
    }
}

#[derive(Default)]
struct State {
    items: Vec<Arc<Genotype>>,
    offsets: OnceLock<Offsets>,
    ordered: OnceLock<Vec<Option<String>>>,
    max_ploidy: OnceLock<i32>,
}
impl State {
    fn resolved(data: LazyData) -> Self {
        let names: Vec<_> = data.sampleNamesInOrder.into_iter().map(Some).collect();
        Self {
            items: data.genotypes,
            offsets: OnceLock::from(Offsets {
                named: data.sampleNameToOffset,
                unnamed: None,
            }),
            ordered: OnceLock::from(names),
            max_ploidy: OnceLock::new(),
        }
    }
    fn offsets(&self) -> &Offsets {
        self.offsets.get_or_init(|| {
            let mut result = Offsets::default();
            for (i, g) in self.items.iter().enumerate() {
                result.put(g.getSampleName(), i as i32);
            }
            result
        })
    }
    fn by_name(&self, key: Option<&str>) -> Result<Option<&Arc<Genotype>>, Error> {
        self.offsets().get(key).map(|i| self.item(i)).transpose()
    }
    fn item(&self, i: i32) -> Result<&Arc<Genotype>, Error> {
        self.items
            .get(i as usize)
            .ok_or_else(|| Error::bounds(i, self.items.len()))
    }
    fn invalidate(&mut self) {
        self.offsets.take();
        self.ordered.take();
    }
}

struct Pending {
    data: Arc<dyn Any + Send + Sync>,
    parse: Box<dyn Fn() -> Result<LazyData, Error> + Send>,
}
pub struct GenotypesContext {
    state: OnceLock<State>,
    pending: Mutex<Option<Pending>>,
    count: i32,
    immutable: bool,
}
impl fmt::Debug for GenotypesContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GenotypesContext")
            .field("size", &self.size())
            .field("lazy", &self.isLazyWithData())
            .field("immutable", &self.immutable)
            .finish()
    }
}
impl Default for GenotypesContext {
    fn default() -> Self {
        Self::create()
    }
}
static EMPTY: GenotypesContext = GenotypesContext {
    state: OnceLock::new(),
    pending: Mutex::new(None),
    count: 0,
    immutable: true,
};
impl GenotypesContext {
    pub const serialVersionUID: i64 = 1;
    pub const NO_GENOTYPES: &'static Self = &EMPTY;
    fn loaded(state: State) -> Self {
        Self {
            count: state.items.len() as i32,
            state: OnceLock::from(state),
            pending: Mutex::new(None),
            immutable: false,
        }
    }
    pub(super) fn deferred(
        data: Arc<dyn Any + Send + Sync>,
        count: i32,
        parse: impl Fn() -> Result<LazyData, Error> + Send + 'static,
    ) -> Self {
        Self {
            state: OnceLock::new(),
            pending: Mutex::new(Some(Pending {
                data,
                parse: Box::new(parse),
            })),
            count,
            immutable: false,
        }
    }
    /// No parser is invoked by size, isEmpty, immutable or isLazyWithData.
    pub fn decode(&self) -> Result<(), Error> {
        if self.state.get().is_none() {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(source) = pending.as_ref() {
                let state = State::resolved((source.parse)()?);
                self.state.get_or_init(|| state);
                *pending = None;
            } else {
                self.state.get_or_init(State::default);
            }
        }
        Ok(())
    }
    fn resolved(&self) -> Result<&State, Error> {
        self.decode()?;
        Ok(self
            .state
            .get()
            .expect("successful decode initializes the context"))
    }
    fn writable(&mut self) -> Result<&mut State, Error> {
        self.checkImmutability()?;
        self.decode()?;
        Ok(self
            .state
            .get_mut()
            .expect("successful decode initializes the context"))
    }
    pub fn getUnparsedGenotypeData<D: Send + Sync + 'static>(&self) -> Option<Arc<D>> {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.as_ref()?.data.clone().downcast().ok()
    }
    pub fn isLazyWithData(&self) -> bool {
        self.state.get().is_none()
            && self
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
    }
    pub fn create() -> Self {
        Self::fromGenotypes(Vec::with_capacity(10))
    }
    pub fn withCapacity(nGenotypes: i32) -> Result<Self, Error> {
        if nGenotypes < 0 {
            return Err(Error::IllegalArgument(format!(
                "Illegal Capacity: {nGenotypes}"
            )));
        }
        Ok(Self::fromGenotypes(Vec::with_capacity(nGenotypes as usize)))
    }
    pub fn fromGenotypes(genotypes: Vec<Arc<Genotype>>) -> Self {
        Self::loaded(State {
            items: genotypes,
            ..State::default()
        })
    }
    pub fn fromOptionalGenotypes(genotypes: Option<Vec<Arc<Genotype>>>) -> Self {
        match genotypes {
            Some(v) => Self::fromGenotypes(v),
            None => {
                let mut empty = Self::fromGenotypes(Vec::new());
                empty.immutable();
                empty
            }
        }
    }
    pub fn createWithLookup(
        genotypes: Vec<Arc<Genotype>>,
        sampleNameToOffset: HashMap<String, i32>,
        sampleNamesInOrder: Vec<String>,
    ) -> Self {
        Self::loaded(State::resolved(LazyData::new(
            genotypes,
            sampleNamesInOrder,
            sampleNameToOffset,
        )))
    }
    pub fn copy(toCopy: &Self) -> Result<Self, Error> {
        Ok(Self::fromGenotypes(toCopy.toArray()?))
    }
    pub fn copyCollection(toCopy: Option<&[Arc<Genotype>]>) -> Self {
        Self::fromOptionalGenotypes(toCopy.map(<[_]>::to_vec))
    }
    pub fn immutable(&mut self) -> &mut Self {
        self.immutable = true;
        self
    }
    pub fn isMutable(&self) -> bool {
        !self.immutable
    }
    pub fn checkImmutability(&self) -> Result<(), Error> {
        if self.immutable {
            Err(Error::UnsupportedOperation(Some(
                "GenotypeMap is currently immutable, but a mutator method was invoked on it".into(),
            )))
        } else {
            Ok(())
        }
    }
    pub fn getGenotypes(&self) -> Result<&[Arc<Genotype>], Error> {
        Ok(&self.resolved()?.items)
    }
    pub fn size(&self) -> i32 {
        self.state
            .get()
            .map_or(self.count, |state| state.items.len() as i32)
    }
    pub fn isEmpty(&self) -> bool {
        self.size() == 0
    }
    pub fn clear(&mut self) -> Result<(), Error> {
        let state = self.writable()?;
        state.invalidate();
        state.items.clear();
        Ok(())
    }
    pub fn add(&mut self, genotype: impl Into<Arc<Genotype>>) -> Result<bool, Error> {
        let state = self.writable()?;
        let g = genotype.into();
        state.ordered.take();
        if let Some(index) = state.offsets.get_mut() {
            index.put(g.getSampleName(), state.items.len() as i32);
        }
        state.items.push(g);
        Ok(true)
    }
    /// Positional insertion and list iterators are unsupported upstream.
    pub fn addAt(&mut self, _i: i32, _genotype: impl Into<Arc<Genotype>>) -> Result<(), Error> {
        Err(Error::UnsupportedOperation(None))
    }
    pub fn addAll(&mut self, genotypes: &[Arc<Genotype>]) -> Result<bool, Error> {
        let state = self.writable()?;
        state.ordered.take();
        if let Some(index) = state.offsets.get_mut() {
            for (i, g) in genotypes.iter().enumerate() {
                index.put(g.getSampleName(), (state.items.len() + i) as i32);
            }
        }
        state.items.extend_from_slice(genotypes);
        Ok(!genotypes.is_empty())
    }
    pub fn addAllAt(&mut self, _i: i32, _genotypes: &[Arc<Genotype>]) -> Result<bool, Error> {
        Err(Error::UnsupportedOperation(None))
    }
    pub fn contains(&self, g: &Arc<Genotype>) -> Result<bool, Error> {
        Ok(self.indexOf(g)? != -1)
    }
    pub fn containsAll(&self, genotypes: &[Arc<Genotype>]) -> Result<bool, Error> {
        let items = self.getGenotypes()?;
        Ok(genotypes
            .iter()
            .all(|g| items.iter().any(|v| Arc::ptr_eq(v, g))))
    }
    pub fn get(&self, i: i32) -> Result<&Arc<Genotype>, Error> {
        self.resolved()?.item(i)
    }
    /// The first computed maximum (or fallback) remains cached, even after
    /// later list edits, as in HTSJDK 5.0.0.
    pub fn getMaxPloidy(&self, defaultPloidy: i32) -> Result<i32, Error> {
        if defaultPloidy < 0 {
            return Err(Error::IllegalArgument(
                "defaultPloidy must be greater than or equal to 0".into(),
            ));
        }
        let state = self.resolved()?;
        Ok(*state.max_ploidy.get_or_init(|| {
            match state.items.iter().map(|g| g.getPloidy()).max() {
                None | Some(0) => defaultPloidy,
                Some(n) => n,
            }
        }))
    }
    pub fn getBySample<'a>(
        &self,
        sampleName: impl Into<Option<&'a str>>,
    ) -> Result<Option<&Arc<Genotype>>, Error> {
        self.resolved()?.by_name(sampleName.into())
    }
    pub fn indexOf(&self, g: &Arc<Genotype>) -> Result<i32, Error> {
        Ok(self
            .getGenotypes()?
            .iter()
            .position(|v| Arc::ptr_eq(v, g))
            .map_or(-1, |i| i as i32))
    }
    pub fn lastIndexOf(&self, g: &Arc<Genotype>) -> Result<i32, Error> {
        Ok(self
            .getGenotypes()?
            .iter()
            .rposition(|v| Arc::ptr_eq(v, g))
            .map_or(-1, |i| i as i32))
    }
    pub fn iterator(&self) -> Result<std::slice::Iter<'_, Arc<Genotype>>, Error> {
        Ok(self.getGenotypes()?.iter())
    }
    pub fn listIterator(&self) -> Result<(), Error> {
        Err(Error::UnsupportedOperation(None))
    }
    pub fn listIteratorAt(&self, _i: i32) -> Result<(), Error> {
        Err(Error::UnsupportedOperation(None))
    }
    pub fn remove(&mut self, i: i32) -> Result<Arc<Genotype>, Error> {
        let state = self.writable()?;
        state.invalidate();
        state.item(i)?;
        Ok(state.items.remove(i as usize))
    }
    pub fn removeGenotype(&mut self, g: &Arc<Genotype>) -> Result<bool, Error> {
        let state = self.writable()?;
        state.invalidate();
        if let Some(i) = state.items.iter().position(|v| Arc::ptr_eq(v, g)) {
            state.items.remove(i);
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn filter_by_identity(
        &mut self,
        genotypes: &[Arc<Genotype>],
        retain: bool,
    ) -> Result<bool, Error> {
        let state = self.writable()?;
        state.invalidate();
        let before = state.items.len();
        let keys: HashSet<_> = genotypes.iter().map(Arc::as_ptr).collect();
        state
            .items
            .retain(|v| keys.contains(&Arc::as_ptr(v)) == retain);
        Ok(before != state.items.len())
    }
    pub fn removeAll(&mut self, genotypes: &[Arc<Genotype>]) -> Result<bool, Error> {
        self.filter_by_identity(genotypes, false)
    }
    pub fn retainAll(&mut self, genotypes: &[Arc<Genotype>]) -> Result<bool, Error> {
        self.filter_by_identity(genotypes, true)
    }
    pub fn set(
        &mut self,
        i: i32,
        genotype: impl Into<Arc<Genotype>>,
    ) -> Result<Arc<Genotype>, Error> {
        let state = self.writable()?;
        state.item(i)?;
        let previous = std::mem::replace(&mut state.items[i as usize], genotype.into());
        state.ordered.take();
        if let Some(index) = state.offsets.get_mut() {
            index.remove(previous.getSampleName());
            index.put(state.items[i as usize].getSampleName(), i);
        }
        Ok(previous)
    }
    pub fn replace(
        &mut self,
        genotype: impl Into<Arc<Genotype>>,
    ) -> Result<Option<Arc<Genotype>>, Error> {
        self.checkImmutability()?;
        let g = genotype.into();
        let offset = self.resolved()?.offsets().get(g.getSampleName());
        offset.map(|i| self.set(i, g)).transpose()
    }
    /// Borrow a range without copying its genotype handles.
    pub fn subList(&self, fromIndex: i32, toIndex: i32) -> Result<&[Arc<Genotype>], Error> {
        let items = self.getGenotypes()?;
        if fromIndex < 0 {
            return Err(Error::IndexOutOfBounds(format!("fromIndex = {fromIndex}")));
        }
        if toIndex > items.len() as i32 {
            return Err(Error::IndexOutOfBounds(format!("toIndex = {toIndex}")));
        }
        if fromIndex > toIndex {
            return Err(Error::IllegalArgument(format!(
                "fromIndex({fromIndex}) > toIndex({toIndex})"
            )));
        }
        Ok(&items[fromIndex as usize..toIndex as usize])
    }
    pub fn toArray(&self) -> Result<Vec<Arc<Genotype>>, Error> {
        Ok(self.getGenotypes()?.to_vec())
    }
    /// Consume the caller's buffer, reusing it if it is large enough. Only
    /// the first unused element is cleared, as in `Collection.toArray(T[])`.
    pub fn toArrayInto(
        &self,
        mut destination: Vec<Option<Arc<Genotype>>>,
    ) -> Result<Vec<Option<Arc<Genotype>>>, Error> {
        let items = self.getGenotypes()?;
        if destination.len() < items.len() {
            return Ok(items.iter().cloned().map(Some).collect());
        }
        for (slot, g) in destination.iter_mut().zip(items) {
            *slot = Some(g.clone());
        }
        if let Some(last) = destination.get_mut(items.len()) {
            *last = None;
        }
        Ok(destination)
    }

    /// An absent sample name is represented by None. A single unnamed
    /// record requires no comparisons during sorting.
    pub fn getSampleNamesOrderedByName(&self) -> Result<&[Option<String>], Error> {
        let state = self.resolved()?;
        if let Some(names) = state.ordered.get() {
            return Ok(names);
        }
        let mut names: Vec<_> = state
            .items
            .iter()
            .map(|g| g.getSampleName().map(str::to_owned))
            .collect();
        if names.len() > 1 && names.iter().any(Option::is_none) {
            return Err(Error::NullPointer("Cannot sort a null sample name".into()));
        }
        names.sort_by(|l, r| {
            l.as_deref()
                .unwrap_or_default()
                .javaCompareTo(r.as_deref().unwrap_or_default())
                .cmp(&0)
        });
        Ok(state.ordered.get_or_init(|| names))
    }
    pub fn getSampleNames(&self) -> Result<HashSet<Option<&str>>, Error> {
        let index = self.resolved()?.offsets();
        let mut names: HashSet<_> = index.named.keys().map(|s| Some(s.as_str())).collect();
        if index.unnamed.is_some() {
            names.insert(None);
        }
        Ok(names)
    }
    pub fn containsSample<'a>(&self, sample: impl Into<Option<&'a str>>) -> Result<bool, Error> {
        Ok(self.resolved()?.offsets().get(sample.into()).is_some())
    }
    pub fn containsSamples<S: AsRef<str>>(
        &self,
        samples: impl IntoIterator<Item = S>,
    ) -> Result<bool, Error> {
        let index = self.resolved()?.offsets();
        Ok(samples
            .into_iter()
            .all(|s| index.named.contains_key(s.as_ref())))
    }
    pub fn iterateInSampleNameOrder(
        &self,
    ) -> Result<impl ExactSizeIterator<Item = &Arc<Genotype>>, Error> {
        let state = self.resolved()?;
        let items = self
            .getSampleNamesOrderedByName()?
            .iter()
            .map(|name| {
                state.by_name(name.as_deref())?.ok_or_else(|| {
                    Error::NullPointer("Sample name has no corresponding genotype".into())
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(items.into_iter())
    }
    /// The explicit order overload preserves unknown sample names as null
    /// entries and allows repeated names.
    pub fn iterateInExplicitOrder<S: AsRef<str>>(
        &self,
        samples: impl IntoIterator<Item = S>,
    ) -> Result<Vec<Option<&Arc<Genotype>>>, Error> {
        let state = self.resolved()?;
        samples
            .into_iter()
            .map(|s| state.by_name(Some(s.as_ref())))
            .collect()
    }
    /// Keep the iteration order of the supplied sample set.
    pub fn subsetToSamples<S: AsRef<str>>(
        &self,
        samples: impl IntoIterator<Item = S>,
    ) -> Result<Self, Error> {
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for s in samples {
            let key = s.as_ref();
            if seen.insert(key.to_owned()) {
                if let Some(g) = self.getBySample(key)? {
                    result.push(g.clone());
                }
            }
        }
        Ok(Self::fromOptionalGenotypes(
            (!seen.is_empty()).then_some(result),
        ))
    }
    pub fn toString(&self) -> Result<String, Error> {
        let records: Vec<_> = self
            .iterateInSampleNameOrder()?
            .map(|g| g.toString())
            .collect();
        Ok(format!("[{}]", records.join(",")))
    }
}
