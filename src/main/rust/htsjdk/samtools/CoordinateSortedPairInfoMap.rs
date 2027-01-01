/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! Mate information grouped by reference. One partition is held in memory,
//! while the rest use append-only files in a private temporary directory.
#![allow(non_snake_case)]

use super::util::{FileAppendStreamLRUCache, TupleElement};
use std::{
    collections::HashMap,
    fmt,
    fs::{self, File},
    hash::Hash,
    io::{self, BufReader, Read, Write},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

/// The stream is borrowed for each call so switching references never leaves
/// a codec holding a closed descriptor.
pub trait PairInfoCodec<K, V> {
    /// Called once before a spill and for each direct append. The stream
    /// stays borrowed by the map and is passed again to each encode call.
    fn setOutputStream(&mut self, _output: &mut dyn Write) -> io::Result<()> {
        Ok(())
    }
    /// Called once before decoding a partition, even when opening it again.
    fn setInputStream(&mut self, _input: &mut dyn Read) -> io::Result<()> {
        Ok(())
    }
    fn encode(&mut self, output: &mut dyn Write, key: &K, value: &V) -> io::Result<()>;
    fn decode(&mut self, input: &mut dyn Read) -> io::Result<(K, V)>;
}

#[derive(Debug)]
pub enum PairInfoMapError {
    IllegalArgument(String),
    IllegalState(String),
    Duplicate(String),
    NoSuchElement,
    UnsupportedOperation,
    Io(io::Error),
}
impl PairInfoMapError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::IllegalState(_) => "java.lang.IllegalStateException",
            Self::Duplicate(_) => "htsjdk.samtools.SAMException",
            Self::Io(error) => error
                .get_ref()
                .and_then(|cause| cause.downcast_ref::<super::SAMException>())
                .map_or(
                    "htsjdk.samtools.SAMException",
                    super::SAMException::getClassName,
                ),
            Self::NoSuchElement => "java.util.NoSuchElementException",
            Self::UnsupportedOperation => "java.lang.UnsupportedOperationException",
        }
    }
    pub fn getMessage(&self) -> Option<&str> {
        match self {
            Self::IllegalArgument(s) | Self::IllegalState(s) | Self::Duplicate(s) => Some(s),
            Self::NoSuchElement | Self::UnsupportedOperation => None,
            Self::Io(error) => error
                .get_ref()
                .and_then(|cause| cause.downcast_ref::<super::SAMException>())
                .and_then(super::SAMException::getMessage)
                .or(Some("Error loading new map from disk.")),
        }
    }
}
impl From<io::Error> for PairInfoMapError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl fmt::Display for PairInfoMapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.className()))
    }
}
impl std::error::Error for PairInfoMapError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        if let Self::Io(e) = self {
            Some(e)
        } else {
            None
        }
    }
}

// Match ordinary Java HashMap bucket traversal, including insertion order
// within buckets and the retained capacity of a cleared map. The API does
// not guarantee iteration order for colliding keys.
fn bucket(key: &impl TupleElement, capacity: usize) -> usize {
    let hash = key.javaHashCode() as u32;
    ((hash ^ (hash >> 16)) as usize) & (capacity - 1)
}
pub(super) struct BucketMap<K, V> {
    items: HashMap<K, (usize, V)>,
    capacity: usize,
    ordinal: usize,
    cache_order: bool,
}
impl<K: Eq + Hash + TupleElement, V> BucketMap<K, V> {
    pub(super) fn new() -> Self {
        Self {
            items: HashMap::new(),
            capacity: 16,
            ordinal: 0,
            cache_order: false,
        }
    }
    pub(super) fn insert(&mut self, key: K, value: V) {
        if let Some(item) = self.items.get_mut(&key) {
            item.1 = value;
            return;
        }
        self.items.insert(key, (self.ordinal, value));
        self.note_insertion();
    }
    fn note_insertion(&mut self) {
        self.ordinal = self.ordinal.wrapping_add(1);
        if self.items.len() > self.capacity / 4 * 3 && self.capacity < (1 << 30) {
            self.capacity *= 2;
        }
    }
    pub(super) fn remove(&mut self, key: &K) -> Option<V> {
        self.items.remove(key).map(|(_, v)| v)
    }
    pub(super) fn entries(&self) -> Vec<(&K, &V)> {
        let mut entries: Vec<_> = self.items.iter().collect();
        if self.cache_order && entries.len() >= 32 {
            // Cache the exact same (bucket, insertion ordinal) pair only
            // for this snapshot. Long names no longer require a full Java
            // string hash for every comparison. No key outlives the sort.
            entries
                .sort_by_cached_key(|(key, (ordinal, _))| (bucket(*key, self.capacity), *ordinal));
        } else {
            entries.sort_unstable_by_key(|(key, (ordinal, _))| {
                (bucket(*key, self.capacity), *ordinal)
            });
        }
        entries
            .into_iter()
            .map(|(key, (_, value))| (key, value))
            .collect()
    }
}

impl<V> BucketMap<String, V> {
    pub(super) fn cache_name_order(&mut self) {
        self.cache_order = true;
    }
}

impl<V, C, O> CoordinateSortedPairInfoMap<String, V, C, O> {
    pub(super) fn cache_name_order(&mut self) {
        self.resident.cache_name_order();
    }
}

use super::util::nio::DeleteOnExitPathHook;

// Java starts at this index with a null map. Once loaded, even this
// index may have a real resident partition.
const INVALID_SEQUENCE_INDEX: i32 = -2;

/// Optional external iteration order. Each instance follows one map's life.
/// Observe puts (true) and removes (false), including misses and replacements.
/// Return None for native traversal, or a permutation of the current keys.
/// On a spill, keys(true) also clears the external resident map for reuse.
/// The reference traversal includes the active index, even when empty.
pub trait PairInfoOrder<K> {
    fn update(&mut self, _key: &K, _put: bool) -> io::Result<()> {
        Ok(())
    }
    fn keys(&mut self, _clear: bool) -> io::Result<Option<Vec<K>>> {
        Ok(None)
    }
    fn updateReference(&mut self, _index: i32, _put: bool) -> io::Result<()> {
        Ok(())
    }
    fn references(&mut self, _active: Option<i32>) -> io::Result<Option<Vec<i32>>> {
        Ok(None)
    }
}
impl<K> PairInfoOrder<K> for () {}

fn check_order<K: Eq + Hash>(
    keys: &[K],
    len: usize,
    contains: impl Fn(&K) -> bool,
) -> io::Result<()> {
    let mut seen = std::collections::HashSet::with_capacity(len);
    if keys.len() != len || !keys.iter().all(|key| contains(key) && seen.insert(key)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid pair map iteration order",
        ));
    }
    Ok(())
}

impl<K: Eq + Hash + TupleElement, V> BucketMap<K, V> {
    pub(super) fn ordered<'a>(&'a self, keys: Option<&'a [K]>) -> io::Result<Vec<(&'a K, &'a V)>> {
        let Some(keys) = keys else {
            return Ok(self.entries());
        };
        check_order(keys, self.items.len(), |k| self.items.contains_key(k))?;
        Ok(keys.iter().map(|key| (key, &self.items[key].1)).collect())
    }
}

pub struct CoordinateSortedPairInfoMap<K, V, C, O = ()> {
    order: O,
    registered: std::collections::HashSet<i32>,
    dir: PathBuf,
    streams: FileAppendStreamLRUCache,
    codec: C,
    active: Option<i32>,
    last_append: Option<i32>,
    iteration_start_failed: bool,
    marking_names: bool,
    resident: BucketMap<K, V>,
    counts: BucketMap<i32, i32>,
}

impl<V, C> CoordinateSortedPairInfoMap<String, V, C, ()> {
    /// For the private duplicate-marking map. String equality implies the
    /// exact same duplicate-key diagnostic, and there is no custom order.
    #[doc(hidden)]
    pub fn enable_marking_name_entries(&mut self) {
        self.marking_names = true;
    }
}

fn directory() -> io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    loop {
        let path = std::env::temp_dir().join(format!(
            "CSPI.tmp.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match builder.create(&path) {
            Ok(()) => {
                let _ = DeleteOnExitPathHook::add(&path);
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(super::util::IOUtil::tempPathFailure(&path, e)),
        }
    }
}

impl<K: Eq + Hash + TupleElement + fmt::Display, V, C: PairInfoCodec<K, V>>
    CoordinateSortedPairInfoMap<K, V, C>
{
    pub fn new(maxOpenFiles: i32, codec: C) -> Result<Self, PairInfoMapError> {
        Self::newWithOrder(maxOpenFiles, codec, ())
    }
}
impl<
        K: Eq + Hash + TupleElement + fmt::Display,
        V,
        C: PairInfoCodec<K, V>,
        O: PairInfoOrder<K>,
    > CoordinateSortedPairInfoMap<K, V, C, O>
{
    pub(crate) fn newWithOrder(
        maxOpenFiles: i32,
        codec: C,
        order: O,
    ) -> Result<Self, PairInfoMapError> {
        let streams = FileAppendStreamLRUCache::new(maxOpenFiles)
            .map_err(PairInfoMapError::IllegalArgument)?;
        Ok(Self {
            order,
            registered: Default::default(),
            dir: directory().map_err(|error| {
                io::Error::new(
                    error.kind(),
                    super::SAMException::withMessageAndCause(
                        "Exception creating temporary directory.",
                        error,
                    ),
                )
            })?,
            streams,
            codec,
            active: None,
            last_append: None,
            iteration_start_failed: false,
            marking_names: false,
            resident: BucketMap::new(),
            counts: BucketMap::new(),
        })
    }
    fn check_not_iterating(&self) -> Result<(), PairInfoMapError> {
        if self.iteration_start_failed {
            return Err(PairInfoMapError::IllegalState(
                "Cannot be called when iteration is in progress".to_owned(),
            ));
        }
        Ok(())
    }
    fn file(&self, index: i32) -> PathBuf {
        self.dir.join(format!("{index}.tmp"))
    }
    fn load(&mut self, index: i32) -> Result<(), PairInfoMapError> {
        if self.active == Some(index) {
            return Ok(());
        }
        // A spill can promote a different writer and a load can remove one.
        self.last_append = None;
        if let Some(previous) = self.active {
            let path = self.file(previous);
            if path.try_exists()? {
                return Err(PairInfoMapError::IllegalState(format!(
                    "{} should not exist.",
                    path.display()
                )));
            }
            if !self.resident.items.is_empty() {
                let mut missing = MissingOutput;
                let output: &mut dyn Write = match self.streams.get(&path)? {
                    Some(stream) => stream,
                    None => &mut missing,
                };
                if self.registered.insert(previous) {
                    let _ = DeleteOnExitPathHook::add(&path);
                }
                self.codec.setOutputStream(output)?;
                let keys = self.order.keys(true)?;
                for (name, value) in self.resident.ordered(keys.as_deref())? {
                    self.codec.encode(output, name, value)?;
                }
                self.order.updateReference(previous, true)?;
                self.counts
                    .insert(previous, self.resident.items.len() as i32);
                self.resident.items.clear();
            }
        }
        self.active = Some(index);
        let path = self.file(index);
        if let Some(mut writer) = self.streams.remove(&path) {
            writer.flush()?;
        }
        self.order.updateReference(index, false)?;
        let count = self.counts.remove(&index);
        if path.try_exists()? {
            let count = count.ok_or_else(|| {
                PairInfoMapError::IllegalState(format!("null numRecords for {}", path.display()))
            })?;
            let mut input = BufReader::new(
                File::open(&path)
                    .map_err(|e| super::util::IOUtil::fileStreamOpenFailure(&path, e))?,
            );
            self.codec.setInputStream(&mut input)?;
            for _ in 0..count {
                let (key, value) = self.codec.decode(&mut input)?;
                if self.resident.items.contains_key(&key) {
                    return Err(PairInfoMapError::Duplicate(format!(
                        "Value was put into PairInfoMap more than once.  {index}: {key}"
                    )));
                }
                self.order.update(&key, true)?;
                self.resident.insert(key, value);
            }
            drop(input);
            fs::remove_file(&path)?;
            self.registered.remove(&index);
            DeleteOnExitPathHook::forgetRemoved(&path);
        } else if count.is_some_and(|n| n > 0) {
            return Err(PairInfoMapError::IllegalState(format!(
                "Non-zero numRecords but {} does not exist",
                path.display()
            )));
        }
        Ok(())
    }
    pub fn put(&mut self, index: i32, key: K, record: V) -> Result<(), PairInfoMapError> {
        self.check_not_iterating()?;
        if self.active.is_none() && index == INVALID_SEQUENCE_INDEX {
            return Err(null_pointer(r#"Cannot invoke "java.util.Map.containsKey(Object)" because "this.mapInRam" is null"#).into());
        }
        if self.active == Some(index) {
            if self.marking_names {
                // One probe instead of contains_key, get_mut and insert.
                // The generic API retains its original callback order.
                use std::collections::hash_map::Entry;
                match self.resident.items.entry(key) {
                    Entry::Occupied(slot) => {
                        let key = slot.key();
                        return Err(PairInfoMapError::IllegalArgument(format!(
                            "Putting value into PairInfoMap that already existed. {index}: {key}"
                        )));
                    }
                    Entry::Vacant(slot) => {
                        self.order.update(slot.key(), true)?;
                        slot.insert((self.resident.ordinal, record));
                    }
                }
                self.resident.note_insertion();
                return Ok(());
            }
            if self.resident.items.contains_key(&key) {
                return Err(PairInfoMapError::IllegalArgument(format!(
                    "Putting value into PairInfoMap that already existed. {index}: {key}"
                )));
            }
            self.order.update(&key, true)?;
            self.resident.insert(key, record);
        } else {
            let mut missing = MissingOutput;
            // Consecutive appends to the same partition already have the
            // correct writer at the head of the LRU. Avoid rebuilding and
            // hashing its path, but still invoke the codec for every record.
            let writer: &mut dyn Write = if self.last_append == Some(index) {
                self.streams.newest_stream().expect("cached append stream")
            } else {
                self.last_append = None;
                let path = self.file(index);
                let stream = self.streams.get(&path)?;
                if self.registered.insert(index) {
                    let _ = DeleteOnExitPathHook::add(&path);
                }
                match stream {
                    Some(stream) => {
                        self.last_append = Some(index);
                        stream
                    }
                    None => &mut missing,
                }
            };
            self.codec.setOutputStream(writer)?;
            self.codec.encode(writer, &key, &record)?;
            self.order.updateReference(index, true)?;
            if let Some((_, count)) = self.counts.items.get_mut(&index) {
                *count = count.wrapping_add(1);
            } else {
                self.counts.insert(index, 1);
            }
        }
        Ok(())
    }
    pub fn remove(&mut self, index: i32, key: &K) -> Result<Option<V>, PairInfoMapError> {
        self.check_not_iterating()?;
        if self.active.is_none() && index == INVALID_SEQUENCE_INDEX {
            return Err(null_pointer(
                r#"Cannot invoke "java.util.Map.remove(Object)" because "this.mapInRam" is null"#,
            )
            .into());
        }
        self.load(index)?;
        self.order.update(key, false)?;
        Ok(self.resident.remove(key))
    }
    pub fn size(&self) -> i32 {
        self.counts
            .items
            .values()
            .fold(self.sizeInRam(), |total, (_, n)| total.wrapping_add(*n))
    }
    pub fn sizeInRam(&self) -> i32 {
        self.resident.items.len() as i32
    }
    fn default_indices(&self) -> Vec<i32> {
        let mut indices: Vec<i32> = self
            .counts
            .entries()
            .into_iter()
            .map(|(index, _)| *index)
            .collect();
        let capacity = (indices.len() * 4 / 3 + 1).max(16).next_power_of_two();
        indices.extend(self.active.filter(|&index| index != INVALID_SEQUENCE_INDEX));
        indices.sort_by_key(|index| bucket(index, capacity));
        indices
    }
    /// An exclusive borrow enforces the upstream prohibition on simultaneous
    /// iteration, insertion or removal. Drop also closes the iterator.
    pub fn iterator(&mut self) -> Result<PairInfoIterator<'_, K, V, C, O>, PairInfoMapError>
    where
        K: Clone,
        V: Clone,
    {
        self.check_not_iterating()?;
        let indices = if let Some(keys) = self.order.references(self.active)? {
            check_order(
                &keys,
                self.counts.items.len() + usize::from(self.active.is_some()),
                |key| self.active == Some(*key) || self.counts.items.contains_key(key),
            )?;
            keys
        } else {
            self.default_indices()
        };
        let mut iter = PairInfoIterator {
            map: self,
            indices: indices.into_iter(),
            keys: Vec::new().into_iter(),
            closed: false,
            advance_failed: false,
        };
        if let Err(error) = iter.advance() {
            // Java sets iterationInProgress before construction. If the
            // initial load fails, no iterator is returned to clear it.
            iter.map.iteration_start_failed = true;
            return Err(error);
        }
        Ok(iter)
    }
}
fn null_pointer(message: &str) -> io::Error {
    io::Error::other(super::SAMException::nullPointer(message))
}

// A zero-capacity cache evicts the stream immediately. Let the codec run
// and fail at the first write, just as a DataOutputStream wrapping null does.
struct MissingOutput;
impl Write for MissingOutput {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(null_pointer(
            r#"Cannot invoke "java.io.OutputStream.write(byte[], int, int)" because "this.out" is null"#,
        ))
    }
    fn flush(&mut self) -> io::Result<()> {
        Err(null_pointer(
            r#"Cannot invoke "java.io.OutputStream.flush()" because "this.out" is null"#,
        ))
    }
}
impl<K, V, C, O> Drop for CoordinateSortedPairInfoMap<K, V, C, O> {
    fn drop(&mut self) {
        // A codec can fail before the new part gets its first count.
        self.streams.discard_all();
        if fs::remove_dir_all(&self.dir)
            .map_or_else(|e| e.kind() == io::ErrorKind::NotFound, |_| true)
        {
            for index in &self.registered {
                DeleteOnExitPathHook::forgetRemoved(&self.dir.join(format!("{index}.tmp")));
            }
            DeleteOnExitPathHook::forgetRemoved(&self.dir);
        }
    }
}

pub struct PairInfoIterator<'a, K, V, C, O = ()> {
    map: &'a mut CoordinateSortedPairInfoMap<K, V, C, O>,
    indices: std::vec::IntoIter<i32>,
    keys: std::vec::IntoIter<K>,
    closed: bool,
    advance_failed: bool,
}
impl<
        K: Eq + Hash + Clone + TupleElement + fmt::Display,
        V: Clone,
        C: PairInfoCodec<K, V>,
        O: PairInfoOrder<K>,
    > PairInfoIterator<'_, K, V, C, O>
{
    fn advance(&mut self) -> Result<(), PairInfoMapError> {
        for index in self.indices.by_ref() {
            self.map.load(index)?;
            if !self.map.resident.items.is_empty() {
                let keys = self.map.order.keys(false)?;
                self.keys = self
                    .map
                    .resident
                    .ordered(keys.as_deref())?
                    .into_iter()
                    .map(|(key, _)| key.clone())
                    .collect::<Vec<_>>()
                    .into_iter();
                break;
            }
        }
        Ok(())
    }
    pub fn close(&mut self) {
        self.closed = true;
    }
    pub fn hasNext(&self) -> Result<bool, PairInfoMapError> {
        if self.closed {
            return Err(PairInfoMapError::IllegalState(
                "Iterator has been closed".to_owned(),
            ));
        }
        if self.advance_failed {
            // The previous partition is exhausted but a failed load left
            // its iterator installed. This is distinct from normal EOF.
            return Err(PairInfoMapError::IllegalState(
                "Should not happen".to_owned(),
            ));
        }
        Ok(self.keys.len() != 0)
    }
    pub fn nextEntry(&mut self) -> Result<(K, V), PairInfoMapError> {
        self.hasNext()?;
        let key = self.keys.next().ok_or(PairInfoMapError::NoSuchElement)?;
        let value = self.map.resident.items[&key].1.clone();
        if self.keys.len() == 0 {
            if let Err(error) = self.advance() {
                self.advance_failed = true;
                return Err(error);
            }
        }
        Ok((key, value))
    }
    pub fn remove(&mut self) -> Result<(), PairInfoMapError> {
        Err(PairInfoMapError::UnsupportedOperation)
    }
}
impl<
        K: Eq + Hash + Clone + TupleElement + fmt::Display,
        V: Clone,
        C: PairInfoCodec<K, V>,
        O: PairInfoOrder<K>,
    > Iterator for PairInfoIterator<'_, K, V, C, O>
{
    type Item = Result<(K, V), PairInfoMapError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.closed || self.keys.len() == 0 {
            None
        } else {
            Some(self.nextEntry())
        }
    }
}
