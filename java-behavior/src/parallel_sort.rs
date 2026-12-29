// Clean-room unit 05, second writing: java.util.Arrays.parallelSort of objects.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/parallel_sort.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 05.

//! A merge sort into four parts, on top of the sequential sort of the same Java version.
//!
//! What is sorted here are small copyable tags. The caller's comparator looks up what they stand for.

mod rearrange;
mod seats;

use crate::object_sort::{sort_by, sort_order, SortFailure};
use seats::Seats;
use std::ops::Range;

type Outcome<E> = Result<(), SortFailure<E>>;

/// Ranges up to this length are always sorted in one piece (R1).
const SMALLEST_SPLIT: usize = 8192;

/// The order in which Java leaves elements that were at the positions `0..n`.
///
/// * `parallelism`: what `ForkJoinPool.getCommonPoolParallelism()` returns in the JVM to be equalled.
/// * `threads`: how many threads may work here, the calling one included; 0 counts as 1.
/// * `compare`: gets two of the original positions and returns what the Java comparator returns.
///   Which comparisons are made is fixed, but their sequence is not if `threads` is above 1.
///
/// After a failure in a range that is sorted in parallel the positions are in their original order:
/// what Java leaves in the array is not determined then. If several independent parts fail, the
/// failure of the leftmost one is returned (R6).
pub fn parallel_sort_order<E: Send>(
    n: usize,
    parallelism: u32,
    threads: usize,
    compare: impl Fn(usize, usize) -> Result<i32, E> + Sync,
) -> (Vec<usize>, Outcome<E>) {
    if !is_split(n, parallelism) {
        return sort_order(n, compare);
    }
    let seats = Seats::new(threads);
    match sort_tags(n, parallelism, &seats, |place| place, compare) {
        Ok(order) => (order, Ok(())),
        Err(failure) => ((0..n).collect(), Err(failure)),
    }
}

/// Sorts the items as Java does. The parameters are those of [`parallel_sort_order`].
///
/// After a failure in a range that is sorted in parallel the items are where they were.
pub fn parallel_sort_by<T: Send + Sync + Clone, E: Send>(
    items: &mut [T],
    parallelism: u32,
    threads: usize,
    compare: impl Fn(&T, &T) -> Result<i32, E> + Sync,
) -> Outcome<E> {
    if !is_split(items.len(), parallelism) {
        return sort_by(items, compare);
    }
    let n = items.len();
    let seats = Seats::new(threads);
    // Tags of 32 bits hold every length of a Java array; with the workspace they take 8 bytes per
    // item. Longer slices have no counterpart in Java, but are sorted by the same rules.
    if u32::try_from(n).is_ok() {
        let ask = |a: u32, b: u32| compare(&items[a as usize], &items[b as usize]);
        let mut tags = sort_tags(n, parallelism, &seats, |place| place as u32, ask)?;
        rearrange::by_tags(items, &mut tags, |tag| tag as usize, &seats);
    } else {
        let ask = |a: usize, b: usize| compare(&items[a], &items[b]);
        let mut tags = sort_tags(n, parallelism, &seats, |place| place, ask)?;
        rearrange::by_tags(items, &mut tags, |tag| tag, &seats);
    }
    Ok(())
}

/// [`parallel_sort_order`] for a caller who knows whether the answers of the comparator depend on
/// the timing of the threads. `None` if they do and the range is sorted in parallel: then the
/// result of the JVM is not determined (R7).
pub fn checked_parallel_sort_order<E: Send>(
    n: usize,
    parallelism: u32,
    threads: usize,
    timing_dependent: bool,
    compare: impl Fn(usize, usize) -> Result<i32, E> + Sync,
) -> Option<(Vec<usize>, Outcome<E>)> {
    let undetermined = timing_dependent && is_split(n, parallelism);
    (!undetermined).then(|| parallel_sort_order(n, parallelism, threads, compare))
}

/// [`parallel_sort_by`], with `None` as for [`checked_parallel_sort_order`].
pub fn checked_parallel_sort_by<T: Send + Sync + Clone, E: Send>(
    items: &mut [T],
    parallelism: u32,
    threads: usize,
    timing_dependent: bool,
    compare: impl Fn(&T, &T) -> Result<i32, E> + Sync,
) -> Option<Outcome<E>> {
    let undetermined = timing_dependent && is_split(items.len(), parallelism);
    (!undetermined).then(|| parallel_sort_by(items, parallelism, threads, compare))
}

/// R1: whether a range is sorted in parts at all.
fn is_split(n: usize, parallelism: u32) -> bool {
    parallelism > 1 && n > SMALLEST_SPLIT
}

/// Returns the tags of the places `0..n` in sorted order.
fn sort_tags<T: Copy + Default + Send + Sync, E: Send>(
    n: usize,
    parallelism: u32,
    seats: &Seats,
    tag: impl Fn(usize) -> T + Sync,
    compare: impl Fn(T, T) -> Result<i32, E> + Sync,
) -> Result<Vec<T>, SortFailure<E>> {
    let parts = (parallelism as usize).saturating_mul(4);
    let sorter = Sorter {
        tag,
        compare,
        bound: SMALLEST_SPLIT.max(n / parts), // R2
        seats,
    };
    // Memory that is zero from the start is first touched by the thread that uses it, or never.
    let mut tags = vec![T::default(); n];
    let mut spare = vec![T::default(); n];
    Ok(match sorter.sort(0, &mut tags, &mut spare)? {
        Buffer::Tags => tags,
        Buffer::Spare => spare,
    })
}

/// Every piece of the range has a place in two buffers of the same length. This tells in which of
/// them its content is. A piece changes over only when enough of it moves in a merge.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Buffer {
    Tags,
    Spare,
}

/// What all threads of one sort share.
struct Sorter<'a, G, F> {
    /// The tag of a place.
    tag: G,
    compare: F,
    /// The greatest length of a piece that is sorted, and of an input that is merged, in one go.
    bound: usize,
    seats: &'a Seats,
}

impl<G: Sync, F: Sync> Sorter<'_, G, F> {
    /// Sorts the piece of the range that starts at `start` (R2, R3).
    fn sort<T, E>(
        &self,
        start: usize,
        tags: &mut [T],
        spare: &mut [T],
    ) -> Result<Buffer, SortFailure<E>>
    where
        T: Copy + Send + Sync,
        E: Send,
        G: Fn(usize) -> T,
        F: Fn(T, T) -> Result<i32, E>,
    {
        if tags.len() <= self.bound {
            for (tag, place) in tags.iter_mut().zip(start..) {
                *tag = (self.tag)(place);
            }
            sort_by(tags, |a, b| (self.compare)(*a, *b))?;
            return Ok(Buffer::Tags);
        }
        let half = tags.len() / 2;
        let quarter = tags.len() / 4;
        self.sort_and_merge(tags, spare, half, |first, tags, spare| {
            self.sort_and_merge(tags, spare, quarter, |second, tags, spare| {
                self.sort(start + first + second, tags, spare)
            })
        })
    }

    /// Sorts the two sides of `cut` with `sort`, which also gets the start of its side, and merges
    /// them.
    fn sort_and_merge<T, E>(
        &self,
        tags: &mut [T],
        spare: &mut [T],
        cut: usize,
        sort: impl Fn(usize, &mut [T], &mut [T]) -> Result<Buffer, SortFailure<E>> + Sync,
    ) -> Result<Buffer, SortFailure<E>>
    where
        T: Copy + Send + Sync,
        E: Send,
        F: Fn(T, T) -> Result<i32, E>,
    {
        let (tags_left, tags_right) = tags.split_at_mut(cut);
        let (spare_left, spare_right) = spare.split_at_mut(cut);
        let sides = self.seats.both(
            || sort(0, tags_left, spare_left),
            || sort(cut, tags_right, spare_right),
        )?;
        // If the sides are in different buffers, the left one, which is not longer, follows the other.
        let (left, buffer) = sides;
        match (left, buffer) {
            (Buffer::Tags, Buffer::Spare) => spare[..cut].copy_from_slice(&tags[..cut]),
            (Buffer::Spare, Buffer::Tags) => tags[..cut].copy_from_slice(&spare[..cut]),
            _ => {}
        }
        let moved = match buffer {
            Buffer::Tags => self.merge(tags, cut, spare)?,
            Buffer::Spare => self.merge(spare, cut, tags)?,
        };
        Ok(match (buffer, moved) {
            (Buffer::Tags, false) | (Buffer::Spare, true) => Buffer::Tags,
            (Buffer::Tags, true) | (Buffer::Spare, false) => Buffer::Spare,
        })
    }

    /// Merges the sorted inputs `from[..cut]` and `from[cut..]`, in independent parts as long as
    /// one is too long (R4). Returns whether the result is in `to`; otherwise it is in `from`.
    fn merge<T, E>(&self, from: &mut [T], cut: usize, to: &mut [T]) -> Result<bool, SortFailure<E>>
    where
        T: Copy + Send + Sync,
        E: Send,
        F: Fn(T, T) -> Result<i32, E>,
    {
        let (left, right) = from.split_at(cut);
        if left.len().max(right.len()) <= self.bound {
            let mixed = self.merge_heads(left, right, to)?;
            if mixed.len() <= from.len() / 2 {
                from[mixed.clone()].copy_from_slice(&to[mixed]);
                return Ok(false);
            }
            copy_around(&mixed, left, right, to);
            return Ok(true);
        }
        let (cut_left, cut_right) = self.divide(left, right)?;
        // If one of the parts has items of one input only, these are in their places already.
        let rest = if cut_right == 0 {
            cut_left..from.len()
        } else if cut_left == left.len() {
            0..cut_left + cut_right
        } else {
            self.merge_divided(left, right, (cut_left, cut_right), to)?;
            return Ok(true);
        };
        let moved = self.merge(
            &mut from[rest.clone()],
            cut - rest.start,
            &mut to[rest.clone()],
        )?;
        if moved {
            let (left, right) = from.split_at(cut);
            copy_around(&rest, left, right, to);
        }
        Ok(moved)
    }

    /// The same for inputs which are not side by side; the result is always in `to`.
    fn merge_apart<T, E>(&self, left: &[T], right: &[T], to: &mut [T]) -> Outcome<E>
    where
        T: Copy + Send + Sync,
        E: Send,
        F: Fn(T, T) -> Result<i32, E>,
    {
        if left.len().max(right.len()) <= self.bound {
            let mixed = self.merge_heads(left, right, to)?;
            copy_around(&mixed, left, right, to);
            return Ok(());
        }
        let cuts = self.divide(left, right)?;
        self.merge_divided(left, right, cuts, to)
    }

    fn merge_divided<T, E>(
        &self,
        left: &[T],
        right: &[T],
        (cut_left, cut_right): (usize, usize),
        to: &mut [T],
    ) -> Outcome<E>
    where
        T: Copy + Send + Sync,
        E: Send,
        F: Fn(T, T) -> Result<i32, E>,
    {
        let (left_low, left_high) = left.split_at(cut_left);
        let (right_low, right_high) = right.split_at(cut_right);
        let (to_low, to_high) = to.split_at_mut(cut_left + cut_right);
        self.seats.both(
            || self.merge_apart(left_low, right_low, to_low),
            || self.merge_apart(left_high, right_high, to_high),
        )?;
        Ok(())
    }

    /// Where the two inputs of a long merge are cut (R4).
    fn divide<T, E>(&self, left: &[T], right: &[T]) -> Result<(usize, usize), SortFailure<E>>
    where
        T: Copy,
        F: Fn(T, T) -> Result<i32, E>,
    {
        if left.len() >= right.len() {
            let middle = left.len() / 2;
            Ok((middle, self.first_not_below(left[middle], right)?))
        } else {
            let middle = right.len() / 2;
            Ok((self.first_not_below(right[middle], left)?, middle))
        }
    }

    /// The first index in `sorted` whose tag is not below `tag`, by bisection (R4).
    fn first_not_below<T, E>(&self, tag: T, sorted: &[T]) -> Result<usize, SortFailure<E>>
    where
        T: Copy,
        F: Fn(T, T) -> Result<i32, E>,
    {
        let (mut from, mut to) = (0, sorted.len());
        while from < to {
            let middle = from + (to - from) / 2;
            if self.ask(tag, sorted[middle])? <= 0 {
                to = middle;
            } else {
                from = middle + 1;
            }
        }
        Ok(from)
    }

    /// Takes the smaller head again and again, the left one if they are equal (R5).
    ///
    /// Only the places between the first item that comes from the right and the last one that
    /// comes from the left are written, and returned: before and after them the result is as if
    /// the right input just followed the left one.
    fn merge_heads<T, E>(
        &self,
        left: &[T],
        right: &[T],
        to: &mut [T],
    ) -> Result<Range<usize>, SortFailure<E>>
    where
        T: Copy,
        F: Fn(T, T) -> Result<i32, E>,
    {
        let nothing = left.len()..left.len();
        let Some((first, mut right)) = right.split_first() else {
            return Ok(nothing);
        };
        let mut start = 0;
        loop {
            match left.get(start) {
                None => return Ok(nothing),
                Some(a) if self.ask(*a, *first)? <= 0 => start += 1,
                Some(_) => break,
            }
        }
        let mut left = &left[start..];
        to[start] = *first;
        let mut filled = start + 1;
        while let (Some((a, left_rest)), Some((b, right_rest))) =
            (left.split_first(), right.split_first())
        {
            if self.ask(*a, *b)? <= 0 {
                to[filled] = *a;
                left = left_rest;
            } else {
                to[filled] = *b;
                right = right_rest;
            }
            filled += 1;
        }
        let end = filled + left.len();
        to[filled..end].copy_from_slice(left);
        Ok(start..end)
    }

    fn ask<T, E>(&self, a: T, b: T) -> Result<i32, SortFailure<E>>
    where
        F: Fn(T, T) -> Result<i32, E>,
    {
        (self.compare)(a, b).map_err(SortFailure::Comparison)
    }
}

/// Completes the output of a merge with what stands before and after the mixed places.
fn copy_around<T: Copy>(mixed: &Range<usize>, left: &[T], right: &[T], to: &mut [T]) {
    to[..mixed.start].copy_from_slice(&left[..mixed.start]);
    to[mixed.end..].copy_from_slice(&right[mixed.end - left.len()..]);
}
