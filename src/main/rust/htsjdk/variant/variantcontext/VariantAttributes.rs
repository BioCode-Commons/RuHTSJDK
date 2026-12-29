/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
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
//! The attributes of a variant or a genotype: a map from names to values, in place
//! of the java.util.HashMap of HTSJDK. It iterates in insertion order. The order of
//! a Java HashMap, where a caller can see it, is that of `InfoOrder`.
//!
//! The INFO field of a VCF line is kept as it is. When something first asks for an entry
//! that may be in it, the field is split into the positions of its names and values. A
//! value becomes a `VariantAttribute` when it is first read. The text `t` of such a value
//! is not empty and stands for `List` of the parts of `t` between commas if there is a
//! comma, and for `String(t)` otherwise. `VCFEncoder` would join the parts with commas
//! again, so it writes `t` itself.

use super::VariantAttribute as Value;
use crate::htsjdk::variant::bcf2::{CheckedInfo, InfoValue};
use crate::htsjdk::{
    samtools::util::fast_hash::{FastHashMap, FastHasher},
    variant::vcf::{VCFHeader, VCFHeaderLineType, VCFPercentEncodedTextTransformer},
};
use std::{
    borrow::Cow,
    collections::HashMap,
    fmt,
    hash::Hasher,
    ops::{Index, Range},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, LazyLock, OnceLock,
    },
};

/// From this size on, a map finds its entries by hash.
const WIDE: usize = 32;

#[derive(Clone, Copy)]
struct Span {
    start: u32,
    end: u32,
}
fn position(n: usize) -> u32 {
    u32::try_from(n).expect("an INFO field is shorter than 4 GiB")
}
impl From<Range<usize>> for Span {
    fn from(range: Range<usize>) -> Self {
        Self {
            start: position(range.start),
            end: position(range.end),
        }
    }
}

#[derive(Clone)]
enum Key {
    Text(Span),
    Shared(Arc<str>),
}

// Equivalence: EQH-INFO-TEXT
enum Slot {
    Text(Span, OnceLock<Box<Value>>),
    Strings(Box<Strings>),
    Owned(Value),
}
// Equivalence: EQH-BCF-READ
/// The strings of a list from BCF with a comma between them. In a box, because every entry of
/// VCF has room for the largest kind of slot.
#[derive(Clone)]
struct Strings {
    text: Box<str>,
    value: OnceLock<Value>,
}
impl Clone for Slot {
    fn clone(&self) -> Self {
        match self {
            Self::Text(span, _) => Self::Text(*span, OnceLock::new()),
            Self::Strings(strings) => Self::Strings(strings.clone()),
            Self::Owned(value) => Self::Owned(value.clone()),
        }
    }
}

#[derive(Clone)]
struct Entry {
    key: Key,
    slot: Slot,
}

/// A value as `VCFEncoder` needs it.
pub(crate) enum Stored<'a> {
    Text(&'a str),
    Value(&'a Value),
}

/// What the header says about INFO fields: the names of its lines, and whether the type of
/// each is Flag.
#[derive(Default)]
pub(crate) struct InfoTypes {
    flags: FastHashMap<String, bool>,
    /// How many fields were split because a program needed their entries.
    splits: AtomicUsize,
}
impl InfoTypes {
    pub(crate) fn take_splits(&self) -> usize {
        self.splits.swap(0, Ordering::Relaxed)
    }
}
impl From<&VCFHeader> for InfoTypes {
    fn from(header: &VCFHeader) -> Self {
        let lines = header.getInfoHeaderLines().into_iter();
        let flags = lines.map(|line| {
            let flag = line.getType() == VCFHeaderLineType::Flag;
            (line.getID().to_owned(), flag)
        });
        Self {
            flags: flags.collect(),
            splits: AtomicUsize::default(),
        }
    }
}

// Equivalence: EQH-INFO-TEXT
/// The INFO field of a line.
#[derive(Clone)]
struct Field {
    text: Arc<str>,
    types: Arc<InfoTypes>,
    /// The version of the file has percent escapes in values.
    escapes: bool,
}

#[derive(Clone, Default)]
struct Store {
    field: Option<Source>,
    /// Empty until the field is split.
    entries: OnceLock<Entries>,
}

#[derive(Clone, Default)]
struct Entries {
    list: Vec<Entry>,
    // Hash of a name to its entry, for wide maps. If two names share a hash, the later
    // one is kept here and `find` compares all names for the other.
    index: Option<FastHashMap<u64, u32>>,
}

// Equivalence: EQH-INFO-TEXT
/// Copies share their entries until one of them changes.
#[derive(Clone)]
pub struct VariantAttributes(Arc<Store>);
impl Default for VariantAttributes {
    /// All new maps share one empty store until their first entry.
    fn default() -> Self {
        static EMPTY: LazyLock<Arc<Store>> = LazyLock::new(Arc::default);
        Self(Arc::clone(&EMPTY))
    }
}

fn hash(key: &str) -> u64 {
    let mut hasher = FastHasher::default();
    hasher.write(key.as_bytes());
    hasher.write_usize(key.len());
    hasher.finish()
}

fn slice(text: &str, span: Span) -> &str {
    &text[span.start as usize..span.end as usize]
}
impl Entry {
    // `text` is the field that the map was made from, if any.
    fn key<'a>(&'a self, text: &'a str) -> &'a str {
        match &self.key {
            Key::Text(span) => slice(text, *span),
            Key::Shared(name) => name,
        }
    }
    fn value<'a>(&'a self, text: &'a str) -> &'a Value {
        match &self.slot {
            Slot::Owned(value) => value,
            Slot::Strings(s) => s.value.get_or_init(|| read(&s.text)),
            Slot::Text(span, value) => value.get_or_init(|| Box::new(read(slice(text, *span)))),
        }
    }
    // Equivalence: EQH-INFO-TEXT
    fn stored<'a>(&'a self, text: &'a str) -> Stored<'a> {
        match &self.slot {
            Slot::Text(span, _) => Stored::Text(slice(text, *span)),
            Slot::Owned(value) => Stored::Value(value),
            Slot::Strings(strings) => Stored::Text(&strings.text),
        }
    }
}
impl Slot {
    fn into_value(self, text: &str) -> Value {
        match self {
            Self::Owned(value) => value,
            Self::Strings(s) => s.value.into_inner().unwrap_or_else(|| read(&s.text)),
            Self::Text(span, value) => value
                .into_inner()
                .map_or_else(|| read(slice(text, span)), |value| *value),
        }
    }
}
fn read(text: &str) -> Value {
    if text.contains(',') {
        Value::List(text.split(',').map(Value::from).collect())
    } else {
        Value::from(text)
    }
}

impl Entries {
    // Equivalence: EQH-INFO-TEXT
    fn find(&self, text: &str, key: &str) -> Option<usize> {
        if let Some(index) = &self.index {
            let i = *index.get(&hash(key))? as usize;
            if self.list[i].key(text) == key {
                return Some(i);
            }
        }
        self.list.iter().position(|entry| entry.key(text) == key)
    }
    // Equivalence: EQH-INFO-TEXT
    // As HashMap.put, a second value for a name takes the place of the first.
    fn put(&mut self, text: &str, key: Key, slot: Slot) -> Option<Slot> {
        let entry = Entry { key, slot };
        let name = entry.key(text);
        if let Some(i) = self.find(text, name) {
            return Some(std::mem::replace(&mut self.list[i].slot, entry.slot));
        }
        if let Some(index) = &mut self.index {
            index.insert(hash(name), self.list.len() as u32);
        }
        self.list.push(entry);
        if self.index.is_none() && self.list.len() > WIDE {
            let hashes = self.list.iter().map(|entry| hash(entry.key(text)));
            self.index = Some(hashes.zip(0..).collect());
        }
        None
    }
}

impl Field {
    fn needed(&self) -> Entries {
        self.types.splits.fetch_add(1, Ordering::Relaxed);
        self.split()
    }
    // Equivalence: EQH-INFO-TEXT
    /// AbstractVCFCodec.parseInfo for a field that is not `.` and has no white space.
    /// A name without `=` that is no flag, and one with nothing behind it, get HTSJDK's
    /// constant for a missing value. A `.` in the file is an ordinary string: the getters
    /// with a default tell the two apart.
    fn split(&self) -> Entries {
        let text = &*self.text;
        let bytes = text.as_bytes();
        let escapes = self.escapes && text.contains('%');
        let decode = |raw: &str| {
            if escapes {
                VCFPercentEncodedTextTransformer::decodePercentEncodedChars(raw).into_owned()
            } else {
                raw.to_owned()
            }
        };
        let mut entries = Entries {
            list: Vec::with_capacity(memchr::memchr_iter(b';', bytes).count() + 1),
            index: None,
        };
        let mut start = 0;
        for end in memchr::memchr_iter(b';', bytes).chain([bytes.len()]) {
            let begin = std::mem::replace(&mut start, end + 1);
            let token = &text[begin..end];
            let (name, slot) = match memchr::memchr(b'=', token.as_bytes()) {
                None => {
                    let other = self.types.flags.get(token).is_some_and(|flag| !flag);
                    let value = if other {
                        Value::Missing
                    } else {
                        Value::Boolean(true)
                    };
                    (begin..end, Slot::Owned(value))
                }
                Some(n) => {
                    let name = begin..begin + n;
                    let value = name.end + 1..end;
                    let raw = &text[value.clone()];
                    let slot = if !escapes && !raw.is_empty() && raw != "0" {
                        Slot::Text(value.into(), OnceLock::new())
                    } else if raw.contains(',') {
                        let parts = raw.split(',').map(|part| Value::String(decode(part)));
                        Slot::Owned(Value::List(parts.collect()))
                    } else {
                        let value = decode(raw);
                        if value == "0" && self.types.flags.get(&text[name.clone()]) == Some(&true)
                        {
                            continue;
                        }
                        Slot::Owned(if value.is_empty() {
                            Value::Missing
                        } else {
                            Value::String(value)
                        })
                    };
                    (name, slot)
                }
            };
            entries.put(text, Key::Text(name.into()), slot);
        }
        entries
    }
}

// Equivalence: EQH-BCF-READ
#[derive(Clone)]
enum Source {
    Vcf(Field),
    Bcf(CheckedInfo),
}

// Records of VCF don't grow because of BCF.
const _: () = assert!(size_of::<Option<Source>>() == size_of::<Field>());
const _: () = assert!(size_of::<Slot>() == size_of::<Value>());

impl Source {
    fn text(&self) -> &str {
        match self {
            Self::Vcf(field) => &field.text,
            Self::Bcf(_) => "",
        }
    }
    fn needed(&self) -> Entries {
        match self {
            Self::Vcf(field) => field.needed(),
            Self::Bcf(info) => {
                let mut entries = Entries {
                    list: Vec::with_capacity(info.len()),
                    index: None,
                };
                info.visit(|key, value| {
                    let slot = match value {
                        InfoValue::Decoded(value) => Slot::Owned(value),
                        InfoValue::Joined(text) => Slot::Strings(Box::new(Strings {
                            text: text.into(),
                            value: OnceLock::new(),
                        })),
                    };
                    entries.put("", Key::Shared(key.clone()), slot);
                });
                entries
            }
        }
    }
}

impl Store {
    fn text(&self) -> &str {
        self.field.as_ref().map_or("", Source::text)
    }
    fn entries(&self) -> &Entries {
        self.entries
            .get_or_init(|| self.field.as_ref().map(Source::needed).unwrap_or_default())
    }
    // Equivalence: EQH-INFO-TEXT
    fn find(&self, key: &str) -> Option<&Entry> {
        // A name that is nowhere in the field needs no search among its entries.
        if self.entries.get().is_none()
            && match &self.field {
                Some(Source::Bcf(_)) => key == "END",
                _ => memchr::memmem::find(self.text().as_bytes(), key.as_bytes()).is_none(),
            }
        {
            return None;
        }
        let entries = self.entries();
        entries.find(self.text(), key).map(|i| &entries.list[i])
    }
}

impl VariantAttributes {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_capacity(capacity: usize) -> Self {
        Self(Arc::new(Store {
            field: None,
            entries: OnceLock::from(Entries {
                list: Vec::with_capacity(capacity),
                index: None,
            }),
        }))
    }
    /// The map that AbstractVCFCodec.parseInfo makes from a field that is not `.` and has no
    /// white space.
    pub(crate) fn from_info(text: &str, types: &Arc<InfoTypes>, escapes: bool) -> Self {
        Self(Arc::new(Store {
            field: Some(Source::Vcf(Field {
                text: text.into(),
                types: Arc::clone(types),
                escapes,
            })),
            entries: OnceLock::new(),
        }))
    }
    pub(crate) fn from_bcf(info: CheckedInfo) -> Self {
        Self(Arc::new(Store {
            field: Some(Source::Bcf(info)),
            entries: OnceLock::new(),
        }))
    }
    /// Split the field on a thread of the pool, for a program that needs the entries of most
    /// records.
    pub(crate) fn split_ahead(&self) {
        match &self.0.field {
            Some(Source::Vcf(field)) => {
                self.0.entries.get_or_init(|| field.split());
            }
            _ => {
                self.0.entries();
            }
        }
    }
    pub(crate) fn is_split(&self) -> bool {
        self.0.field.is_none() || self.0.entries.get().is_some()
    }
    fn list(&self) -> &[Entry] {
        &self.0.entries().list
    }
    /// The text and the entries, for a change.
    fn parts(&mut self) -> (&str, &mut Entries) {
        self.0.entries();
        let store = Arc::make_mut(&mut self.0);
        let text = store.field.as_ref().map_or("", Source::text);
        (text, store.entries.get_mut().expect("split above"))
    }

    pub fn len(&self) -> usize {
        self.list().len()
    }
    pub fn is_empty(&self) -> bool {
        self.list().is_empty()
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.find(key).map(|entry| entry.value(self.0.text()))
    }
    pub fn get_key_value(&self, key: &str) -> Option<(&str, &Value)> {
        let (entry, text) = (self.0.find(key)?, self.0.text());
        Some((entry.key(text), entry.value(text)))
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.0.find(key)?;
        let (text, entries) = self.parts();
        let i = entries.find(text, key)?;
        let slot = &mut entries.list[i].slot;
        if !matches!(slot, Slot::Owned(_)) {
            *slot = Slot::Owned(slot.clone().into_value(text));
        }
        match slot {
            Slot::Owned(value) => Some(value),
            _ => None,
        }
    }
    pub fn contains_key(&self, key: &str) -> bool {
        self.0.find(key).is_some()
    }
    pub fn insert(&mut self, key: String, value: Value) -> Option<Value> {
        let (text, entries) = self.parts();
        let previous = entries.put(text, Key::Shared(key.into()), Slot::Owned(value))?;
        Some(previous.into_value(text))
    }
    /// As `insert`, for a name that many maps share.
    pub(crate) fn put_shared(&mut self, key: &Arc<str>, value: Value) {
        let (text, entries) = self.parts();
        entries.put(text, Key::Shared(Arc::clone(key)), Slot::Owned(value));
    }
    pub(super) fn put_all(&mut self, other: &Self) {
        if self.is_empty() {
            self.clone_from(other);
            return;
        }
        for (key, value) in other {
            self.insert(key.to_owned(), value.clone());
        }
    }
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.0.find(key)?;
        let (text, entries) = self.parts();
        let i = entries.find(text, key)?;
        let entry = entries.list.remove(i);
        entries.index = None;
        Some(entry.slot.into_value(text))
    }
    /// Keep the entries that the function accepts. It can change their values.
    pub fn retain(&mut self, mut keep: impl FnMut(&str, &mut Value) -> bool) {
        for (key, mut value) in std::mem::take(self) {
            if keep(&key, &mut value) {
                self.insert(key, value);
            }
        }
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn iter(&self) -> Iter<'_> {
        Iter {
            text: self.0.text(),
            entries: self.list().iter(),
        }
    }
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &str> + Clone {
        self.list().iter().map(|entry| entry.key(self.0.text()))
    }
    pub fn values(&self) -> impl ExactSizeIterator<Item = &Value> + Clone {
        self.list().iter().map(|entry| entry.value(self.0.text()))
    }
    pub fn into_keys(self) -> impl ExactSizeIterator<Item = String> {
        (0..self.len()).map(move |i| self.list()[i].key(self.0.text()).to_owned())
    }
    /// Adds the names that are not in the list yet.
    pub(super) fn add_new_keys(&self, names: &mut Vec<Arc<str>>) {
        for entry in self.list() {
            let key = entry.key(self.0.text());
            if !names.iter().any(|name| &**name == key) {
                names.push(match &entry.key {
                    Key::Shared(name) => Arc::clone(name),
                    Key::Text(_) => key.into(),
                });
            }
        }
    }
    // Equivalence: EQH-INFO-TEXT
    /// The names and stored values for one pass. A field that is not split yet is split for
    /// this pass only, so that a record in a long list does not grow when it is written.
    pub(crate) fn stored(&self) -> StoredEntries<'_> {
        StoredEntries {
            text: self.0.text(),
            entries: match (self.0.entries.get(), &self.0.field) {
                (None, Some(field)) => Cow::Owned(field.needed()),
                _ => Cow::Borrowed(self.0.entries()),
            },
        }
    }
    /// An empty map over the same INFO field, for values made from the ones here.
    pub(super) fn emptied(&self) -> Self {
        Self(Arc::new(Store {
            field: self.0.field.clone(),
            entries: OnceLock::from(Entries {
                list: Vec::with_capacity(self.len()),
                index: None,
            }),
        }))
    }
    /// Put the entry with this name of `source`, the map that this one was `emptied` from,
    /// with another value or with its own.
    pub(super) fn put_from(&mut self, source: &Self, key: &str, value: Option<Value>) {
        let Some(entry) = source.0.find(key) else {
            return;
        };
        let slot = value.map_or_else(|| entry.slot.clone(), Slot::Owned);
        let (text, entries) = self.parts();
        entries.put(text, entry.key.clone(), slot);
    }
    pub(crate) fn get_stored(&self, key: &str) -> Option<Stored<'_>> {
        self.0.find(key).map(|entry| entry.stored(self.0.text()))
    }
}

pub(crate) struct StoredEntries<'a> {
    text: &'a str,
    entries: Cow<'a, Entries>,
}
impl StoredEntries<'_> {
    pub(crate) fn iter(&self) -> impl ExactSizeIterator<Item = (&str, Stored<'_>)> {
        let entries = self.entries.list.iter();
        entries.map(|entry| (entry.key(self.text), entry.stored(self.text)))
    }
}

/// The names and values of a map, in insertion order.
#[derive(Clone)]
pub struct Iter<'a> {
    text: &'a str,
    entries: std::slice::Iter<'a, Entry>,
}
impl<'a> Iterator for Iter<'a> {
    type Item = (&'a str, &'a Value);
    fn next(&mut self) -> Option<Self::Item> {
        let entry = self.entries.next()?;
        Some((entry.key(self.text), entry.value(self.text)))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.entries.size_hint()
    }
}
impl ExactSizeIterator for Iter<'_> {}
impl<'a> IntoIterator for &'a VariantAttributes {
    type Item = (&'a str, &'a Value);
    type IntoIter = Iter<'a>;
    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}
impl IntoIterator for VariantAttributes {
    type Item = (String, Value);
    type IntoIter = std::vec::IntoIter<(String, Value)>;
    fn into_iter(mut self) -> Self::IntoIter {
        let (text, entries) = self.parts();
        entries.index = None;
        let entries = std::mem::take(&mut entries.list).into_iter();
        let entries = entries.map(|e| (e.key(text).to_owned(), e.slot.into_value(text)));
        entries.collect::<Vec<_>>().into_iter()
    }
}

impl fmt::Debug for VariantAttributes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}
impl PartialEq for VariantAttributes {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .all(|(key, value)| other.get(key) == Some(value))
    }
}
impl<Q: AsRef<str> + ?Sized> Index<&Q> for VariantAttributes {
    type Output = Value;
    fn index(&self, key: &Q) -> &Value {
        self.get(key.as_ref()).expect("no entry found for key")
    }
}
impl Extend<(String, Value)> for VariantAttributes {
    fn extend<I: IntoIterator<Item = (String, Value)>>(&mut self, entries: I) {
        for (key, value) in entries {
            self.insert(key, value);
        }
    }
}
impl FromIterator<(String, Value)> for VariantAttributes {
    fn from_iter<I: IntoIterator<Item = (String, Value)>>(entries: I) -> Self {
        let mut map = Self::new();
        map.extend(entries);
        map
    }
}
impl<const N: usize> From<[(String, Value); N]> for VariantAttributes {
    fn from(entries: [(String, Value); N]) -> Self {
        entries.into_iter().collect()
    }
}
impl From<HashMap<String, Value>> for VariantAttributes {
    fn from(entries: HashMap<String, Value>) -> Self {
        entries.into_iter().collect()
    }
}
impl From<VariantAttributes> for HashMap<String, Value> {
    fn from(entries: VariantAttributes) -> Self {
        entries.into_iter().collect()
    }
}
