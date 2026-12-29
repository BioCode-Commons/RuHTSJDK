// Clean-room unit 05, second writing: java.util.Arrays.parallelSort of objects.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/parallel_sort.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 05.

//! Brings items into the order of their tags, in place.

use super::seats::Seats;

/// In every stretch of this many places one is looked for that no item crosses.
const STRETCH: usize = 1 << 12;

/// To move fewer items than this takes no longer than to start a thread for them.
const SMALLEST_SHARE: usize = 1 << 15;

/// The same for looking through tags, which is much faster.
const SMALLEST_SCAN: usize = 1 << 20;

/// Place k gets the item that is at `index(tags[k])`; `tags` must hold every place once, and their
/// order must be that of the places.
///
/// If the items are nearly in order, the range falls into parts that no item leaves. These are
/// independent, and short enough for the processor's cache.
pub(super) fn by_tags<T: Send, I: Copy + Ord + Send + Sync>(
    items: &mut [T],
    tags: &mut [I],
    index: impl Fn(I) -> usize + Sync,
    seats: &Seats,
) {
    let work = Work {
        index,
        seats,
        share: SMALLEST_SHARE.max(tags.len().div_ceil(seats.threads() * 2)),
    };
    let cuts = work.cuts(tags);
    if cuts.is_empty() {
        fill_in_turn(items, tags, work.index);
    } else {
        work.fill_parts(items, tags, 0, &cuts);
    }
}

struct Work<'a, G> {
    index: G,
    seats: &'a Seats,
    /// Work on so many places or fewer is not divided among threads.
    share: usize,
}

impl<G: Sync> Work<'_, G> {
    /// Finds places which no item crosses, at most one in each stretch: all before such a place
    /// come from before it.
    fn cuts<I: Copy + Ord + Sync>(&self, tags: &[I]) -> Vec<usize>
    where
        G: Fn(I) -> usize,
    {
        let mut cuts = Vec::new();
        let mut before = 0; // the greatest index in the stretches before this one
        for (number, greatest) in (1..).zip(self.greatest_in_each_stretch(tags)) {
            before = before.max(greatest);
            let mut highest = before;
            let start = number * STRETCH;
            let end = start + STRETCH;
            for (place, tag) in (start..end).zip(tags.iter().skip(start)) {
                if highest < place {
                    cuts.push(place);
                    break;
                }
                // No place in this stretch is above such an index.
                if highest >= end {
                    break;
                }
                highest = highest.max((self.index)(*tag));
            }
        }
        cuts
    }

    fn greatest_in_each_stretch<I: Copy + Ord + Sync>(&self, tags: &[I]) -> Vec<usize>
    where
        G: Fn(I) -> usize,
    {
        if tags.len() <= self.share.max(SMALLEST_SCAN) {
            // The compiler finds a fast loop for the tags themselves, not for their indices.
            let greatest = |tags: &[I]| tags.iter().copied().max().map(&self.index);
            return tags.chunks(STRETCH).filter_map(greatest).collect();
        }
        let middle = tags.len().div_ceil(STRETCH) / 2 * STRETCH;
        let (left, right) = tags.split_at(middle);
        let (mut all, rest) = self.seats.both_succeed(
            || self.greatest_in_each_stretch(left),
            || self.greatest_in_each_stretch(right),
        );
        all.extend(rest);
        all
    }

    /// Does the parts between the cuts, for a slice that begins at the place `start`.
    fn fill_parts<T: Send, I: Copy + Send>(
        &self,
        items: &mut [T],
        tags: &mut [I],
        start: usize,
        cuts: &[usize],
    ) where
        G: Fn(I) -> usize,
    {
        let number = cuts.len() / 2;
        let Some(&cut) = cuts.get(number) else {
            let index = |tag| (self.index)(tag) - start;
            // Cycles are the faster way as long as they stay in the cache, and by far the slower
            // one beyond it.
            if items.len() <= 2 * STRETCH {
                fill_by_cycles(items, tags, index);
            } else {
                fill_in_turn(items, tags, index);
            }
            return;
        };
        let divided = items.len() > self.share;
        let (items_low, items_high) = items.split_at_mut(cut - start);
        let (tags_low, tags_high) = tags.split_at_mut(cut - start);
        let (cuts_low, cuts_high) = (&cuts[..number], &cuts[number + 1..]);
        let mut low = || self.fill_parts(items_low, tags_low, start, cuts_low);
        let mut high = || self.fill_parts(items_high, tags_high, cut, cuts_high);
        if divided {
            self.seats.both_succeed(low, high);
        } else {
            low();
            high();
        }
    }
}

/// The places are filled in turn, place k with the item of tags[k]. The item that was in place k
/// goes where the other one came from, and tags[k] is set to that place. So an item whose place has
/// been filled already is found by following the tags to a place not yet filled. Every swap makes
/// one such search one step longer, so there are at most as many steps as items.
fn fill_in_turn<T, I: Copy>(items: &mut [T], tags: &mut [I], index: impl Fn(I) -> usize) {
    for place in 0..items.len() {
        let mut from = tags[place];
        while index(from) < place {
            from = tags[index(from)];
        }
        if index(from) != place {
            tags[place] = from;
            items.swap(place, index(from));
        }
    }
}

/// Every item goes to the place that the one before it in its cycle has just left. The tags on the
/// way are set to their own places, which marks them as done.
fn fill_by_cycles<T, I: Copy>(items: &mut [T], tags: &mut [I], index: impl Fn(I) -> usize) {
    for place in 0..items.len() {
        let mut from = tags[place];
        let mut hole = place;
        while index(from) != place {
            items.swap(hole, index(from));
            hole = index(from);
            (tags[hole], from) = (from, tags[hole]);
        }
        tags[place] = from;
    }
}
