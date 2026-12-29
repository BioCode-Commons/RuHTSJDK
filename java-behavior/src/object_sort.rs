// Clean-room unit 04, second writing: sorting objects (java.util.Arrays.sort, Collections.sort, List.sort).
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/object_sort.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 04.

//! Stable ordering by original index, with observable comparison and failure order.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortFailure<E> {
    /// The original error from a comparison.
    Comparison(E),
    /// A block exhausted the saved part of a merge.
    IllegalArgument(&'static str),
}

pub const CONTRACT_VIOLATED: &str = "Comparison method violates its general contract!";

/// Returns the original index at each position, including on failure.
/// A comparison error during a merge can leave some indices repeated and others absent.
/// Only the sign of a successful comparison matters.
pub fn sort_order<E>(
    n: usize,
    mut compare: impl FnMut(usize, usize) -> Result<i32, E>,
) -> (Vec<usize>, Result<(), SortFailure<E>>) {
    let (end, descending) = match scan(0, n, &mut compare) {
        Ok(first) => first,
        Err(e) => return ((0..n).collect(), Err(e)),
    };
    if end == n {
        let order = if descending {
            (0..n).rev().collect()
        } else {
            (0..n).collect()
        };
        return (order, Ok(()));
    }
    let mut order: Vec<_> = (0..n).collect();
    let outcome = Session::new(compare).arrange(&mut order, (end, descending));
    (order, outcome)
}

/// Applies the positions from [`sort_order`] even if a comparison fails.
/// Only repeated occurrences of the same index require cloning.
pub fn sort_by<T: Clone, E>(
    items: &mut [T],
    mut compare: impl FnMut(&T, &T) -> Result<i32, E>,
) -> Result<(), SortFailure<E>> {
    let n = items.len();
    let mut by_index = |i: usize, j: usize| compare(&items[i], &items[j]);
    let (end, descending) = scan(0, n, &mut by_index)?;
    if end == n {
        if descending {
            items.reverse();
        }
        return Ok(());
    }

    // Two small local arrays avoid heap allocations for short inputs.
    const LOCAL: usize = 64;
    let mut local_order: [usize; LOCAL];
    let mut allocated;
    let order = if n <= LOCAL {
        local_order = std::array::from_fn(|i| i);
        &mut local_order[..n]
    } else {
        allocated = (0..n).collect::<Vec<_>>();
        &mut allocated[..]
    };
    let outcome = Session::new(by_index).arrange(order, (end, descending));
    let mut local_destination;
    let mut allocated_destination;
    let destination = if n <= LOCAL {
        local_destination = [0; LOCAL];
        &mut local_destination[..n]
    } else {
        allocated_destination = vec![0; n];
        &mut allocated_destination[..]
    };

    // R14: give each extra occurrence its own unused source slot.
    if matches!(outcome, Err(SortFailure::Comparison(_))) {
        let uses = &mut *destination;
        for &index in order.iter() {
            uses[index] += 1;
        }
        let mut vacant = 0;
        for index in order.iter_mut() {
            if uses[*index] > 1 {
                uses[*index] -= 1;
                while uses[vacant] != 0 {
                    vacant += 1;
                }
                items[vacant] = items[*index].clone();
                *index = vacant;
                vacant += 1;
            }
        }
    }

    // Place destinations in order. The inverse map identifies which
    // destination now needs the item displaced by each swap.
    for (to, &from) in order.iter().enumerate() {
        destination[from] = to;
    }
    for i in 0..items.len() {
        let from = order[i];
        if i != from {
            let displaced = destination[i];
            items.swap(i, from);
            destination[from] = displaced;
            order[displaced] = from;
        }
    }
    outcome
}

// R5 (E04, E09): return the boundary to erase, or wait for another run.
fn next_boundary(cuts: &[usize], done: bool) -> Option<usize> {
    let mut lengths = cuts.windows(2).rev().map(|w| w[1] - w[0]);
    let c = lengths.next()?;
    let b = lengths.next()?;
    let last = cuts.len() - 2;
    if let Some(a) = lengths.next() {
        if a < c {
            return Some(last - 1); // Also implies A <= B + C.
        }
        if a <= b + c || lengths.next().is_some_and(|z| z <= a + b) {
            return Some(last);
        }
    }
    (done || b <= c).then_some(last)
}

// R7: the candidate interval is always in increasing array coordinates.
fn bisect<E>(
    mut candidates: Range<usize>,
    mut precedes: impl FnMut(usize) -> Result<bool, E>,
) -> Result<usize, E> {
    while !candidates.is_empty() {
        let middle = (candidates.start + candidates.end) / 2;
        if precedes(middle)? {
            candidates.start = middle + 1;
        } else {
            candidates.end = middle;
        }
    }
    Ok(candidates.start)
}

// R2: the unvisited suffix still contains its original indices.
#[inline(always)]
fn scan<E>(
    start: usize,
    n: usize,
    compare: &mut impl FnMut(usize, usize) -> Result<i32, E>,
) -> Result<(usize, bool), SortFailure<E>> {
    if start + 1 >= n {
        // R1, R2
        return Ok((n, false));
    }
    let mut negative = |i: usize| {
        compare(i, i - 1)
            .map(|v| v < 0)
            .map_err(SortFailure::Comparison)
    };
    let mut end = start + 2;
    let descending = negative(start + 1)?;
    if descending {
        while end < n && negative(end)? {
            end += 1;
        }
    } else {
        while end < n && !negative(end)? {
            end += 1;
        }
    }
    Ok((end, descending))
}

struct Session<F> {
    compare: F,
    threshold: usize,
}

impl<E, F: FnMut(usize, usize) -> Result<i32, E>> Session<F> {
    fn new(compare: F) -> Self {
        Self {
            compare,
            threshold: 7, // R9: shared by every merge of this sort.
        }
    }

    #[inline]
    fn ask(&mut self, i: usize, j: usize) -> Result<i32, SortFailure<E>> {
        // R14: propagate the error before doing any more writes.
        (self.compare)(i, j).map_err(SortFailure::Comparison)
    }

    // R4: do not move the new index until the last comparison succeeds.
    #[inline]
    fn extend(
        &mut self,
        order: &mut [usize],
        start: usize,
        end: usize,
        target: usize,
    ) -> Result<(), SortFailure<E>> {
        for index in end..target {
            let mut place = start;
            let mut limit = index;
            // R3, R4: at most 31 candidates, hence five probes suffice.
            for _ in 0..5 {
                if place == limit {
                    break;
                }
                let mid = (place + limit) / 2;
                if self.ask(index, order[mid])? < 0 {
                    limit = mid;
                } else {
                    place = mid + 1;
                }
            }
            match index - place {
                0 => (),
                1 => order.swap(place, index),
                _ => {
                    order.copy_within(place..index, place + 1);
                    order[place] = index;
                }
            }
        }
        Ok(())
    }

    fn arrange(
        &mut self,
        order: &mut [usize],
        mut run: (usize, bool),
    ) -> Result<(), SortFailure<E>> {
        let n = order.len();
        if n < 32 {
            // R3: only one run, no merge setup.
            let (end, descending) = run;
            if descending {
                order[..end].reverse();
            }
            return self.extend(order, 0, end, n);
        }
        // R3: round up after retaining the top five bits.
        let shift = (usize::BITS - n.leading_zeros()).saturating_sub(5);
        let minimum = n.div_ceil(1 << shift);
        let mut cuts = Vec::with_capacity(16);
        cuts.push(0);
        let mut storage = Vec::with_capacity((n / 2).min(512));
        let mut start = 0;
        loop {
            let (end, descending) = run;
            if descending {
                order[start..end].reverse(); // R14: only after the scan succeeds.
            }

            // R3, R4: complete each search before moving its element.
            let target = n.min(start + minimum);
            self.extend(order, start, end, target)?;
            let end = end.max(target);
            cuts.push(end);
            // R5: resolve pending joins before examining the next suffix.
            while let Some(k) = next_boundary(&cuts, end == n) {
                let start = cuts[k - 1];
                let pair = &mut order[start..cuts[k + 1]];
                self.join(pair, cuts[k] - start, &mut storage)?;
                cuts.remove(k);
            }
            if end == n {
                return Ok(());
            }
            start = end;
            run = scan(start, n, &mut self.compare)?;
        }
    }

    #[inline(always)]
    fn cut<const BACK: bool>(
        &mut self,
        key: usize,
        side: Side,
        run: &[usize],
    ) -> Result<usize, SortFailure<E>> {
        // R6: equality puts a member of A to the left of a member of B.
        let mut precedes = |i: usize| {
            let answer = self.ask(key, run[i])?;
            Ok(match side {
                A => answer >= 0,
                B => answer > 0,
            })
        };

        // R7: one-based distances from the chosen end are powers of two.
        let mut distance = 1;
        while distance <= run.len() {
            let i = if BACK {
                run.len() - distance
            } else {
                distance - 1
            };
            if precedes(i)? == BACK {
                break;
            }
            distance *= 2;
        }

        // R7: exclude both probes. The previous distance is zero
        // when the first probe already crossed the cut.
        let near = distance / 2;
        let far = (distance - 1).min(run.len());
        let candidates = if BACK {
            run.len() - far..run.len() - near
        } else {
            near..far
        };
        bisect(candidates, precedes)
    }

    fn join(
        &mut self,
        pair: &mut [usize],
        split: usize,
        storage: &mut Vec<usize>,
    ) -> Result<(), SortFailure<E>> {
        // R8: trim A's prefix first, then B's suffix.
        let start = self.cut::<false>(pair[split], A, &pair[..split])?;
        if start == split {
            return Ok(());
        }
        let b = self.cut::<true>(pair[split - 1], B, &pair[split..])?;
        if b == 0 {
            return Ok(());
        }
        let a = split - start;
        let slots = &mut pair[start..split + b];
        // R8: in a tie save A and fill from the front.
        if a <= b {
            self.fill::<false>(slots, a, storage)
        } else {
            self.fill::<true>(slots, a, storage)
        }
    }

    #[inline(always)]
    fn singles<const BACK: bool>(
        &mut self,
        window: &mut Window<BACK>,
    ) -> Result<(), SortFailure<E>> {
        // R9: keep the losing index, but compare it afresh each time.
        let mut a = window.next(A);
        let mut b = window.next(B);
        let mut wins_a = 0;
        let mut wins_b = 0;
        loop {
            let dest = window.output(1).start;
            if (self.ask(b, a)? < 0) != BACK {
                window.slots[dest] = b;
                window.b -= 1;
                wins_b += 1;
                wins_a = 0;
                if !window.active() || wins_b == self.threshold {
                    break;
                }
                b = window.next(B);
            } else {
                window.slots[dest] = a;
                window.a -= 1;
                wins_a += 1;
                wins_b = 0;
                if !window.active() || wins_a == self.threshold {
                    break;
                }
                a = window.next(A);
            }
        }
        Ok(())
    }

    fn fill<const BACK: bool>(
        &mut self,
        slots: &mut [usize],
        a: usize,
        storage: &mut Vec<usize>,
    ) -> Result<(), SortFailure<E>> {
        let b = slots.len() - a;
        storage.clear();
        storage.extend_from_slice(if BACK { &slots[a..] } else { &slots[..a] });
        let mut window = Window::<BACK> {
            slots,
            saved: storage,
            a,
            b,
        };
        let resident = Window::<BACK>::RESIDENT;
        let saved = Window::<BACK>::SAVED;
        window.place(resident, 1); // R8: the first choice was already made.
        'writing: while window.active() {
            self.singles(&mut window)?;
            if !window.active() {
                break;
            }
            loop {
                // R11: search A first in either direction. R12 applies to each write.
                let mut longest = 0;
                for (side, other) in [(A, B), (B, A)] {
                    let run = window.pending(side);
                    let key = window.next(other);
                    let cut = self.cut::<BACK>(key, side, run)?;
                    let count = if BACK { run.len() - cut } else { cut };
                    longest = longest.max(count);
                    window.place(side, count);
                    if !window.active() {
                        break 'writing;
                    }
                    // R11: the search key itself is next, already in hand.
                    let dest = window.output(1).start;
                    window.slots[dest] = key;
                    match other {
                        A => window.a -= 1,
                        B => window.b -= 1,
                    }
                    if !window.active() {
                        break 'writing;
                    }
                }

                // R10, R11: update only on transition to another round or singles.
                if longest >= 7 {
                    self.threshold = (self.threshold - 1).max(1);
                } else {
                    self.threshold += 1;
                    break;
                }
            }
        }
        // R13: a full saved block has already been written.
        if window.count(saved) == 0 {
            return Err(SortFailure::IllegalArgument(CONTRACT_VIOLATED));
        }
        // R12: the last saved element belongs at the far end.
        window.place(resident, window.count(resident));
        window.place(saved, window.count(saved));
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    A,
    B,
}
use Side::{A, B};

// Both unread sources and the open output are prefixes when writing
// backward, suffixes when writing forward. Only their lengths change.
struct Window<'a, const BACK: bool> {
    slots: &'a mut [usize],
    saved: &'a [usize],
    a: usize,
    b: usize,
}

impl<const BACK: bool> Window<'_, BACK> {
    // R8: saving B determines the backward direction.
    const SAVED: Side = if BACK { B } else { A };
    const RESIDENT: Side = if BACK { A } else { B };

    fn active(&self) -> bool {
        // R12: stop at one saved element or zero resident elements.
        self.count(Self::RESIDENT) > 0 && self.count(Self::SAVED) > 1
    }

    fn count(&self, side: Side) -> usize {
        match side {
            A => self.a,
            B => self.b,
        }
    }

    fn source(&self, side: Side) -> &[usize] {
        if side == Self::SAVED {
            self.saved
        } else {
            self.slots
        }
    }

    // Range occupied by the next count elements of any input or output.
    fn span(len: usize, remaining: usize, count: usize) -> Range<usize> {
        let start = if BACK {
            remaining - count
        } else {
            len - remaining
        };
        start..start + count
    }

    fn output(&self, count: usize) -> Range<usize> {
        Self::span(self.slots.len(), self.a + self.b, count)
    }

    fn next(&self, side: Side) -> usize {
        let source = self.source(side);
        source[Self::span(source.len(), self.count(side), 1).start]
    }

    fn pending(&self, side: Side) -> &[usize] {
        let source = self.source(side);
        let count = self.count(side);
        &source[Self::span(source.len(), count, count)]
    }

    fn place(&mut self, side: Side, count: usize) {
        if count == 0 {
            return;
        }
        let dest = self.output(count);
        let src = Self::span(self.source(side).len(), self.count(side), count);
        if side == Self::SAVED {
            self.slots[dest].copy_from_slice(&self.saved[src]);
        } else {
            self.slots.copy_within(src, dest.start);
        }
        match side {
            A => self.a -= count,
            B => self.b -= count,
        }
    }
}
