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
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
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
    named: Arc<HashMap<String, i32>>,
    unnamed: Option<i32>,
}
impl Offsets {
    fn put(&mut self, key: Option<&str>, i: i32) {
        if let Some(name) = key {
            Arc::make_mut(&mut self.named).insert(name.to_owned(), i);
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
            Arc::make_mut(&mut self.named).remove(name);
        } else {
            self.unnamed = None;
        }
    }
}

#[derive(Default)]
struct State {
    items: Vec<Arc<Genotype>>,
    offsets: OnceLock<Offsets>,
    ordered: OnceLock<Arc<Vec<Option<String>>>>,
}
impl State {
    fn resolved(data: LazyData) -> Self {
        let names: Vec<_> = data.sampleNamesInOrder.into_iter().map(Some).collect();
        Self::with_shared_lookup(
            data.genotypes,
            Arc::new(data.sampleNameToOffset),
            Arc::new(names),
        )
    }
    fn with_shared_lookup(
        items: Vec<Arc<Genotype>>,
        named: Arc<HashMap<String, i32>>,
        ordered: Arc<Vec<Option<String>>>,
    ) -> Self {
        Self {
            items,
            offsets: OnceLock::from(Offsets {
                named,
                unnamed: None,
            }),
            ordered: OnceLock::from(ordered),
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

type SharedCalls = (
    Vec<Arc<Genotype>>,
    Arc<HashMap<String, i32>>,
    Arc<Vec<Option<String>>>,
);

struct Pending {
    data: Arc<dyn Any + Send + Sync>,
    parse: Box<dyn Fn() -> Result<State, Error> + Send>,
}
pub struct GenotypesContext {
    state: OnceLock<State>,
    pending: Mutex<Option<Pending>>,
    max_ploidy: OnceLock<i32>,
    count: i32,
    immutable: AtomicBool,
}

// HTSJDK initializes both the maximum ploidy and the genotype-type counters
// to zero *before* iterating the calls. If a lazy parser fails, only the
// initiating getter reports that exception. Its zero cache survives even a
// successful later decode. Keep the parser itself available for other reads.
pub(super) fn cache_before_decode<T: Default>(
    cache: &OnceLock<T>,
    compute: impl FnOnce() -> Result<T, Error>,
) -> Result<&T, Error> {
    let mut failure = None;
    let value = cache.get_or_init(|| match compute() {
        Ok(value) => value,
        Err(error) => {
            failure = Some(error);
            T::default()
        }
    });
    failure.map_or(Ok(value), Err)
}
/// Java's InOrderIterator, keeping lookup lazy until a name is consumed.
/// Unknown samples yield Ok(None), distinct from exhaustion of the iterator.
pub struct InOrderIterator<'ctx, I> {
    context: &'ctx GenotypesContext,
    lookup: Option<(&'ctx State, &'ctx Offsets)>,
    names: I,
}

impl<'ctx, 'name, I> InOrderIterator<'ctx, I>
where
    I: ExactSizeIterator<Item = Option<&'name str>>,
{
    pub fn hasNext(&self) -> bool {
        self.names.len() != 0
    }

    pub fn nextOrError(&mut self) -> Result<Option<&'ctx Arc<Genotype>>, Error> {
        self.next().unwrap_or_else(|| {
            Err(Error::Decode {
                class: "java.util.NoSuchElementException".into(),
                message: None,
            })
        })
    }

    pub fn remove(&mut self) -> Result<(), Error> {
        Err(Error::UnsupportedOperation(None))
    }
}

impl<'ctx, 'name, I> Iterator for InOrderIterator<'ctx, I>
where
    I: ExactSizeIterator<Item = Option<&'name str>>,
{
    type Item = Result<Option<&'ctx Arc<Genotype>>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        // The source advances before the lookup, including on a failed lazy decode.
        self.names.next().map(|name| {
            // A shared context borrow prevents mutation while this iterator exists.
            // Cache only a successful parse. The next name can retry a failed parse.
            let (state, offsets) = match self.lookup {
                Some(pair) => pair,
                None => {
                    let state = self.context.resolved()?;
                    let pair = (state, state.offsets());
                    self.lookup = Some(pair);
                    pair
                }
            };
            offsets.get(name).map(|i| state.item(i)).transpose()
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.names.size_hint()
    }
}

impl<'name, I> ExactSizeIterator for InOrderIterator<'_, I> where
    I: ExactSizeIterator<Item = Option<&'name str>>
{
}

type SampleNames<'a> =
    std::iter::Map<std::slice::Iter<'a, Option<String>>, fn(&'a Option<String>) -> Option<&'a str>>;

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
    max_ploidy: OnceLock::new(),
    count: 0,
    immutable: AtomicBool::new(true),
};
impl GenotypesContext {
    pub const serialVersionUID: i64 = 1;
    pub const NO_GENOTYPES: &'static Self = &EMPTY;
    fn loaded(state: State) -> Self {
        Self {
            count: state.items.len() as i32,
            state: OnceLock::from(state),
            pending: Mutex::new(None),
            max_ploidy: OnceLock::new(),
            immutable: AtomicBool::new(false),
        }
    }
    pub(super) fn deferred(
        data: Arc<dyn Any + Send + Sync>,
        count: i32,
        parse: impl Fn() -> Result<LazyData, Error> + Send + 'static,
    ) -> Self {
        Self::deferred_state(data, count, move || parse().map(State::resolved))
    }
    /// Keep the original typed payload available to readers and retries.
    /// Only the decoded calls are specific to this record.
    pub(crate) fn deferred_with_shared_lookup<D: Send + Sync + 'static>(
        data: D,
        count: i32,
        named: Arc<HashMap<String, i32>>,
        ordered: Arc<Vec<Option<String>>>,
        parse: impl Fn(&D) -> Result<Vec<Arc<Genotype>>, Error> + Send + 'static,
    ) -> Self {
        Self::deferred_with_current_lookup(data, count, move |raw| {
            Ok((parse(raw)?, named.clone(), ordered.clone()))
        })
    }
    /// A text codec resolves its current header when it parses the calls.
    /// Keep both lookups from that same parse, including after a retry.
    pub(crate) fn deferred_with_current_lookup<D: Send + Sync + 'static>(
        data: D,
        count: i32,
        parse: impl Fn(&D) -> Result<SharedCalls, Error> + Send + 'static,
    ) -> Self {
        let data = Arc::new(data);
        Self::deferred_state(data.clone(), count, move || {
            let (items, named, ordered) = parse(data.as_ref())?;
            Ok(State::with_shared_lookup(items, named, ordered))
        })
    }
    fn deferred_state(
        data: Arc<dyn Any + Send + Sync>,
        count: i32,
        parse: impl Fn() -> Result<State, Error> + Send + 'static,
    ) -> Self {
        Self {
            state: OnceLock::new(),
            max_ploidy: OnceLock::new(),
            pending: Mutex::new(Some(Pending {
                data,
                parse: Box::new(parse),
            })),
            count,
            immutable: AtomicBool::new(false),
        }
    }
    /// No parser is invoked by size, isEmpty, immutable or isLazyWithData.
    pub fn decode(&self) -> Result<(), Error> {
        if self.state.get().is_none() {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(source) = pending.as_ref() {
                let state = (source.parse)()?;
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
    /// A VCF header has one stable sample order and one lookup table across
    /// records. A later edit detaches the map and invalidates the order.
    pub(crate) fn with_shared_lookup(
        items: Vec<Arc<Genotype>>,
        named: Arc<HashMap<String, i32>>,
        ordered: Arc<Vec<Option<String>>>,
    ) -> Self {
        Self::loaded(State::with_shared_lookup(items, named, ordered))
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
        self.freeze();
        self
    }
    // Builder copies share the same collection. Freezing only changes the
    // access flag, never the lazy payload or its decode state.
    pub(super) fn freeze(&self) {
        self.immutable.store(true, Ordering::Relaxed);
    }
    pub fn isMutable(&self) -> bool {
        !self.immutable.load(Ordering::Relaxed)
    }
    pub fn checkImmutability(&self) -> Result<(), Error> {
        if !self.isMutable() {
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
    // An empty collection must not trigger lazy decoding.
    #[allow(dead_code)]
    fn containsAny(&self, genotypes: &[Arc<Genotype>]) -> Result<bool, Error> {
        for genotype in genotypes {
            if self.contains(genotype)? {
                return Ok(true);
            }
        }
        Ok(false)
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
        Ok(*cache_before_decode(&self.max_ploidy, || {
            Ok(match self.iterator()?.map(|g| g.getPloidy()).max() {
                None | Some(0) => defaultPloidy,
                Some(n) => n,
            })
        })?)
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
    /// record requires no comparisons during sorting. Java installs the
    /// list before sorting, so a failed sort leaves the partially ordered
    /// list available until a genotype edit invalidates it.
    pub fn getSampleNamesOrderedByName(&self) -> Result<&[Option<String>], Error> {
        let state = self.resolved()?;
        let mut failure = None;
        let names = state.ordered.get_or_init(|| {
            let mut names: Vec<_> = state
                .items
                .iter()
                .map(|g| g.getSampleName().map(str::to_owned))
                .collect();
            failure = order_sample_names(&mut names).err();
            Arc::new(names)
        });
        failure.map_or(Ok(names.as_slice()), Err)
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
    /// The containsSamples overload for collections that include a null name.
    pub fn containsOptionalSamples<'a>(
        &self,
        samples: impl IntoIterator<Item = Option<&'a str>>,
    ) -> Result<bool, Error> {
        let index = self.resolved()?.offsets();
        Ok(samples.into_iter().all(|name| index.get(name).is_some()))
    }
    /// The Java explicit-order overload defers all genotype access to next().
    /// An exact-size name iterator lets hasNext inspect the cursor without
    /// consuming a name. Use None for a null name.
    pub fn iterateInExplicitOrderLazy<'name, S>(
        &self,
        samples: S,
    ) -> InOrderIterator<'_, S::IntoIter>
    where
        S: IntoIterator<Item = Option<&'name str>>,
        S::IntoIter: ExactSizeIterator,
    {
        InOrderIterator {
            context: self,
            lookup: None,
            names: samples.into_iter(),
        }
    }

    /// Java obtains the default name order before constructing the iterator.
    /// A missing lookup is still returned as a null entry on traversal.
    pub fn iterateInSampleNameOrderLazy(
        &self,
    ) -> Result<InOrderIterator<'_, SampleNames<'_>>, Error> {
        let names: SampleNames<'_> = self
            .getSampleNamesOrderedByName()?
            .iter()
            .map(Option::as_deref);
        Ok(self.iterateInExplicitOrderLazy(names))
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
    /// An input None selects the unnamed sample. An output None indicates
    /// that the requested sample did not occur in this collection.
    pub fn iterateInExplicitOptionalOrder<'a>(
        &self,
        samples: impl IntoIterator<Item = Option<&'a str>>,
    ) -> Result<Vec<Option<&Arc<Genotype>>>, Error> {
        let state = self.resolved()?;
        samples
            .into_iter()
            .map(|name| state.by_name(name))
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
    /// Preserve the iteration order of a nullable sample set.
    pub fn subsetToOptionalSamples<'a>(
        &self,
        samples: impl IntoIterator<Item = Option<&'a str>>,
    ) -> Result<Self, Error> {
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for name in samples {
            if !seen.insert(name) {
                continue;
            }
            if let Some(g) = self.getBySample(name)? {
                result.push(g.clone());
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

// The normal path only needs UTF-16 ordering. When a name is null the
// partially sorted prefix is observable on the second call. Reconstruct
// the boundaries of completed runs in OpenJDK 17's natural-order sort.
// Each completed range can use Rust's stable sort, since it contains no
// nulls. The unfinished suffix keeps its original order.
fn order_sample_names(names: &mut [Option<String>]) -> Result<(), Error> {
    fn compare(a: &Option<String>, b: &Option<String>) -> std::cmp::Ordering {
        a.as_deref()
            .unwrap_or_default()
            .javaCompareTo(b.as_deref().unwrap_or_default())
            .cmp(&0)
    }
    fn null_comparable(site: &str) -> Error {
        Error::NullPointer(format!(
            "Cannot invoke \"java.lang.Comparable.compareTo(Object)\" because \"{site}\" is null"
        ))
    }
    if names.len() < 2 {
        return Ok(());
    }
    let Some(first_null) = names.iter().position(Option::is_none) else {
        names.sort_by(compare);
        return Ok(());
    };

    // For a natural run shorter than the minimum, binary insertion extends
    // it. The minimum is the top five bits rounded up for any remainder.
    let mut minimum = names.len();
    let mut remainder = 0;
    while minimum >= 32 {
        remainder |= minimum & 1;
        minimum >>= 1;
    }
    minimum += remainder;
    let mut runs = Vec::new();
    let mut start = 0;
    while start < first_null {
        if start + 1 == first_null {
            return Err(null_comparable("a[runHi]"));
        }
        let descending = compare(&names[start + 1], &names[start]).is_lt();
        let mut end = start + 2;
        while end < first_null && compare(&names[end], &names[end - 1]).is_lt() == descending {
            end += 1;
        }
        if end == first_null {
            // The failing comparison precedes any descending-run reversal.
            return Err(null_comparable("a[runHi]"));
        }
        end = end.max((start + minimum).min(names.len()));
        names[start..end.min(first_null)].sort_by(compare);
        if end > first_null {
            return Err(null_comparable("pivot"));
        }
        runs.push((start, end));
        while let Some(i) = next_run_merge(&runs) {
            let left = runs[i].0;
            let right = runs.remove(i + 1).1;
            names[left..right].sort_by(compare);
            runs[i].1 = right;
        }
        start = end;
    }
    match names.get(first_null + 1) {
        // A singleton final run fails the initial comparison of its merge.
        None => Err(null_comparable("key")),
        Some(None) => Err(null_comparable("a[runHi]")),
        Some(Some(_)) => Err(Error::NullPointer(
            "Cannot read field \"value\" because \"anotherString\" is null".into(),
        )),
    }
}

// Collapse completed runs according to the natural-order sort's stack
// invariant. No forced final collapse is needed before a null comparison.
fn next_run_merge(runs: &[(usize, usize)]) -> Option<usize> {
    let i = runs.len().checked_sub(2)?;
    let size = |j: usize| runs[j].1 - runs[j].0;
    if (i >= 1 && size(i - 1) <= size(i) + size(i + 1))
        || (i >= 2 && size(i - 2) <= size(i - 1) + size(i))
    {
        Some(if size(i - 1) < size(i + 1) { i - 1 } else { i })
    } else {
        (size(i) <= size(i + 1)).then_some(i)
    }
}
