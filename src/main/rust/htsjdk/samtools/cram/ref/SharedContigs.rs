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
//! Contigs in memory, for all reference sources of the process.
//!
//! In HTSJDK each source has a map with weak references to its contigs. They mostly live until the
//! next garbage collection, so a contig that is asked for again is often still there. Here a
//! contig that nobody uses is freed at once. In place of that, sources of the same file share their
//! contigs, and a contig that had to be read again is kept, as long as there is room.

pub(super) use crate::htsjdk::samtools::util::parallelism::lock;
use crate::htsjdk::samtools::{
    reference::{ContigIdentity, ContigPlace, FileIdentity, ReferenceSequenceFile},
    util::{heap_limit, StringUtil},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, LazyLock, Mutex, Weak,
    },
};

pub(super) type Bases = Arc<Vec<u8>>;

/// A contig of a file, or what a single source calls it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum Key {
    Place(ContigPlace),
    Name(String),
    Piece(ContigPlace, usize),
}

// Equivalence: EQH-CRAM-CONTIGS
/// What is known about a contig. Who reads it holds the lock, so that others who want the same
/// contig wait for it.
#[derive(Debug, Default)]
pub(super) struct Loaded {
    pub(super) bases: Weak<Vec<u8>>,
    /// How often it was read
    times: u32,
    kept: bool,
    transfers: Option<Vec<usize>>,
}

// Equivalence: EQH-CRAM-CONTIGS
/// The contigs of one file, or of one source.
#[derive(Debug)]
pub(super) struct Contigs {
    /// For the entries in `Kept`
    number: u64,
    pub(super) file: Option<FileIdentity>,
    seen: AtomicU64,
    slots: Mutex<HashMap<Key, Arc<Mutex<Loaded>>>>,
}

static FILES: Mutex<Vec<Weak<Contigs>>> = Mutex::new(Vec::new());
static NUMBER: AtomicU64 = AtomicU64::new(0);
/// Whether contigs did not fit at some time. Until then `use_pieces` is false for all of them.
static SCARCE: AtomicBool = AtomicBool::new(false);

impl Contigs {
    /// For one source only
    pub(super) fn private() -> Arc<Self> {
        Arc::new(Self::new(None))
    }
    fn new(file: Option<FileIdentity>) -> Self {
        Self {
            number: NUMBER.fetch_add(1, Ordering::Relaxed),
            file,
            seen: AtomicU64::new(0),
            slots: Mutex::default(),
        }
    }
    /// Those that all sources of this file have together
    pub(super) fn of(file: &FileIdentity) -> Arc<Self> {
        let mut files = lock(&FILES);
        files.retain(|contigs| contigs.strong_count() > 0);
        let mut known = files.iter().filter_map(Weak::upgrade);
        if let Some(contigs) = known.find(|c| c.file.as_ref() == Some(file)) {
            return contigs;
        }
        let contigs = Arc::new(Self::new(Some(file.clone())));
        files.push(Arc::downgrade(&contigs));
        contigs
    }
    pub(super) fn slot(&self, key: &Key) -> Arc<Mutex<Loaded>> {
        let mut slots = lock(&self.slots);
        if let Some(slot) = slots.get(key) {
            return Arc::clone(slot);
        }
        Arc::clone(slots.entry(key.clone()).or_default())
    }
    /// Note a contig that was read. If it was read before, it is kept from now on.
    pub(super) fn put(&self, key: &Key, loaded: &mut Loaded, bases: &Bases) {
        if loaded.times == 0 {
            let size = bases.len() as u64;
            if self.seen.fetch_add(size, Ordering::Relaxed) + size > heap_limit::for_reuse() {
                SCARCE.store(true, Ordering::Relaxed);
            }
        }
        loaded.bases = Arc::downgrade(bases);
        loaded.times = loaded.times.saturating_add(1);
        if loaded.times >= 2 {
            loaded.kept = true;
            keep((self.number, key.clone()), bases);
        }
    }
    // Equivalence: EQH-CRAM-PIECES
    /// Whether `use_pieces` can be true for any contig. With many small contigs it takes time to
    /// look for one.
    pub(super) fn scarce() -> bool {
        SCARCE.load(Ordering::Relaxed)
    }
    // Equivalence: EQH-CRAM-PIECES
    /// The working set exceeds the budget, or this contig was already kept and evicted.
    pub(super) fn use_pieces(&self, key: &Key) -> bool {
        let slot = self.slot(key);
        let loaded = lock(&slot);
        loaded.times > 0
            && loaded.bases.strong_count() == 0
            && (self.seen.load(Ordering::Relaxed) > heap_limit::for_reuse() || loaded.kept)
    }

    // Equivalence: EQH-CRAM-PIECES
    /// Only a successful whole read on the same file and index authorizes a piece.
    pub(super) fn read_range(
        &self,
        file: &mut dyn ReferenceSequenceFile,
        name: &str,
        identity: &ContigIdentity,
        range: std::ops::Range<usize>,
    ) -> Option<Vec<u8>> {
        let slot = self.slot(&Key::Place(identity.place));
        let mut loaded = lock(&slot);
        if loaded.times == 0 || loaded.bases.strong_count() != 0 {
            return None;
        }
        let length = identity.length() as usize;
        heap_limit::check(length).ok()?;
        let starts = loaded.transfers.get_or_insert_with(|| identity.transfers());
        let mut result = Vec::with_capacity(range.len());
        let mut at = range.start;
        while at < range.end {
            let (first, end) = if starts.is_empty() {
                let first = at / PIECE * PIECE;
                (first, (first + PIECE).min(length))
            } else {
                let next = starts.partition_point(|&start| start <= at);
                (
                    starts[next - 1],
                    starts.get(next).copied().unwrap_or(length),
                )
            };
            let id = (self.number, Key::Piece(identity.place, first));
            let cached = lock(&KEPT).get(&id);
            let piece = match cached {
                Some(bases) => bases,
                None => {
                    let sequence = file
                        .getSubsequenceAt(name, first as i64 + 1, end as i64)
                        .ok()??;
                    let mut bases = sequence.into_bases();
                    if bases.len() != end - first
                        || file.contig_identity(name).as_ref() != Some(identity)
                    {
                        return None;
                    }
                    StringUtil::toUpperCaseInPlace(&mut bases);
                    let bases = Arc::new(bases);
                    keep(id, &bases);
                    bases
                }
            };
            let stop = end.min(range.end);
            result.extend_from_slice(&piece[at - first..stop - first]);
            at = stop;
        }
        Some(result)
    }

    /// The contig was used again.
    pub(super) fn touch(&self, key: &Key) {
        if BYTES.load(Ordering::Relaxed) > 0 {
            lock(&KEPT).touch(&(self.number, key.clone()));
        }
    }
}
impl Drop for Contigs {
    fn drop(&mut self) {
        if BYTES.load(Ordering::Relaxed) > 0 {
            let freed = lock(&KEPT).forget(self.number);
            drop(freed);
        }
    }
}

// In scattered reads a larger piece saves few seeks and displaces neighbours.
const PIECE: usize = 1024;
const MAX_PIECE_BYTES: u64 = 16 << 20;

type Id = (u64, Key);

// Equivalence: EQH-CRAM-CONTIGS
/// The contigs that stay without a user. The one that was not used for the longest time goes first.
#[derive(Default)]
struct Kept {
    clock: u64,
    contigs: HashMap<Id, (u64, Bases)>,
    order: BTreeMap<u64, Id>,
    pieces: BTreeSet<u64>,
    piece_bytes: u64,
}

static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);
/// The size of all contigs in `KEPT`. It changes only under that lock.
static BYTES: AtomicU64 = AtomicU64::new(0);

impl Kept {
    fn get(&mut self, id: &Id) -> Option<Bases> {
        let bases = self.contigs.get(id)?.1.clone();
        self.touch(id);
        Some(bases)
    }
    fn insert(&mut self, id: Id, bases: Bases) -> Option<Bases> {
        let old = self.remove(&id);
        BYTES.fetch_add(bases.len() as u64, Ordering::Relaxed);
        self.clock += 1;
        if matches!(id.1, Key::Piece(..)) {
            self.pieces.insert(self.clock);
            self.piece_bytes += bases.len() as u64;
        }
        self.order.insert(self.clock, id.clone());
        self.contigs.insert(id, (self.clock, bases));
        old
    }
    fn remove(&mut self, id: &Id) -> Option<Bases> {
        let (time, bases) = self.contigs.remove(id)?;
        self.order.remove(&time);
        if matches!(id.1, Key::Piece(..)) {
            self.pieces.remove(&time);
            self.piece_bytes -= bases.len() as u64;
        }
        BYTES.fetch_sub(bases.len() as u64, Ordering::Relaxed);
        Some(bases)
    }
    fn touch(&mut self, id: &Id) {
        if let Some((time, _)) = self.contigs.get_mut(id) {
            self.clock += 1;
            self.order.remove(time);
            if matches!(id.1, Key::Piece(..)) {
                self.pieces.remove(time);
                self.pieces.insert(self.clock);
            }
            *time = self.clock;
            self.order.insert(self.clock, id.clone());
        }
    }
    fn forget(&mut self, number: u64) -> Vec<Bases> {
        let ids = self.contigs.keys().filter(|(n, _)| *n == number);
        let ids = ids.cloned().collect::<Vec<_>>();
        ids.iter().filter_map(|id| self.remove(id)).collect()
    }
    fn shrink(&mut self, limit: u64) -> Vec<Bases> {
        let mut freed = Vec::new();
        while self.piece_bytes > MAX_PIECE_BYTES.min(limit / 4) || self.pieces.len() > 4096 {
            let time = self.pieces.first().expect("pieces in memory");
            let id = self.order[time].clone();
            freed.extend(self.remove(&id));
        }
        while BYTES.load(Ordering::Relaxed) > limit {
            let Some((_, id)) = self.order.first_key_value() else {
                break;
            };
            SCARCE.store(true, Ordering::Relaxed);
            let id = id.clone();
            freed.extend(self.remove(&id));
        }
        freed
    }
}

// Equivalence: EQH-CRAM-CONTIGS
fn keep(id: Id, bases: &Bases) {
    let limit = heap_limit::for_reuse();
    if bases.len() as u64 > limit {
        return;
    }
    let mut kept = lock(&KEPT);
    let old = kept.insert(id, Arc::clone(bases));
    let freed = kept.shrink(limit);
    // Freeing a contig takes time.
    drop(kept);
    drop((old, freed));
}

// Equivalence: EQH-CRAM-CONTIGS
/// Leave at most `limit` bytes of contigs that nobody uses. Data that a file needs come first, as a
/// JVM clears weak references before it runs out of memory.
pub(crate) fn shrink(limit: u64) {
    if BYTES.load(Ordering::Relaxed) > limit {
        let freed = lock(&KEPT).shrink(limit);
        drop(freed);
    }
}

#[cfg(test)]
impl Contigs {
    pub(super) fn simulate_pressure(&self) {
        self.seen.store(u64::MAX / 2, Ordering::Relaxed);
        SCARCE.store(true, Ordering::Relaxed);
    }
}
