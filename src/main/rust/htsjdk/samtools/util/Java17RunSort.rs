//! Object sorting for JDK 17 compatibility.
//!
//! A wrapping comparison can be non-transitive, so run detection, the order
//! of operands, binary-search midpoints and even galloping affect the result.
//! Keep this path separate from the native sort for total comparators.

use super::SortingError;

const MIN_MERGE: usize = 32;
const GALLOP: usize = 7;

pub(super) fn sort<T>(
    items: &mut [T],
    parallelism: usize,
    comparator: &impl Fn(&T, &T) -> i32,
) -> Result<(), SortingError> {
    by_index(items, parallelism, |rows, i, j| {
        comparator(&rows[i], &rows[j])
    })
}

pub(super) fn sort_cached<T>(
    items: &mut [T],
    parallelism: usize,
    comparator: &impl Fn(&T, &T) -> i32,
    append: fn(&T, &mut Vec<u8>) -> bool,
) -> Result<(), SortingError> {
    // A contiguous table avoids one allocation and one pointer per name.
    // Drop the entire table if even one record needs the ordinary path.
    let mut starts = Vec::with_capacity(items.len() + 1);
    let mut bytes = Vec::with_capacity(items.len().saturating_mul(24));
    starts.push(0u32);
    for item in items.iter() {
        if !append(item, &mut bytes) || bytes.len() > u32::MAX as usize {
            return sort(items, parallelism, comparator);
        }
        starts.push(bytes.len() as u32);
    }
    let key = |i: usize| &bytes[starts[i] as usize..starts[i + 1] as usize];
    let compare = |a: u32, b: u32| key(a as usize).cmp(key(b as usize)) as i32;
    let mut order: Vec<u32> = (0..items.len() as u32).collect();
    if parallelism <= 1 || order.len() <= MIN_GRANULARITY {
        leaf(&mut order, &compare)?;
    } else {
        let grain = (order.len() / parallelism / 4).max(MIN_GRANULARITY);
        let mut temp = vec![0; order.len()];
        keyed_quarters(
            &mut order,
            &mut temp,
            grain,
            parallelism.saturating_add(1),
            &compare,
        )?;
    }
    move_rows(items, &mut order);
    Ok(())
}

// Only compact immutable keys and disjoint index ranges cross threads.
// The codec, callbacks and the records themselves stay with their owner.
fn both(
    budget: usize,
    left: impl FnOnce(usize) -> Result<(), SortingError> + Send,
    right: impl FnOnce(usize) -> Result<(), SortingError>,
) -> Result<(), SortingError> {
    if budget < 2 {
        left(1)?;
        return right(1);
    }
    std::thread::scope(|scope| {
        let a = scope.spawn(move || left(budget / 2));
        let b = right(budget - budget / 2);
        a.join().unwrap_or_else(|p| std::panic::resume_unwind(p))?;
        b
    })
}

fn keyed_quarters(
    order: &mut [u32],
    temp: &mut [u32],
    grain: usize,
    budget: usize,
    cmp: &(impl Fn(u32, u32) -> i32 + Sync),
) -> Result<(), SortingError> {
    if budget < 2 || order.len() < 32768 || order.len() <= grain {
        return quarters(order, temp, grain, cmp);
    }
    let half = order.len() / 2;
    let q = half / 2;
    let (l, r) = order.split_at_mut(half);
    let (a, b) = temp.split_at_mut(half);
    let part = |run: &mut [u32], scratch: &mut [u32], n| {
        let (x, y) = run.split_at_mut(q);
        let (u, v) = scratch.split_at_mut(q);
        both(
            n,
            |p| keyed_quarters(x, u, grain, p, cmp),
            |p| keyed_quarters(y, v, grain, p, cmp),
        )?;
        split_merge(x, y, scratch, grain, cmp);
        Ok(())
    };
    both(budget, |n| part(l, a, n), |n| part(r, b, n))?;
    split_merge(a, b, order, grain, cmp);
    Ok(())
}

fn by_index<T>(
    items: &mut [T],
    parallelism: usize,
    comparator: impl Fn(&[T], usize, usize) -> i32,
) -> Result<(), SortingError> {
    if items.len() < 2 {
        return Ok(());
    }
    // SortingCollection caps each run at i32::MAX entries. Work on indices
    // to support non-Clone records and leave them untouched on rejection.
    let mut order: Vec<u32> = (0..items.len() as u32).collect();
    let compare = |a: u32, b: u32| comparator(items, a as usize, b as usize);
    if parallelism <= 1 || order.len() <= MIN_GRANULARITY {
        leaf(&mut order, &compare)?;
    } else {
        let grain = (order.len() / parallelism / 4).max(MIN_GRANULARITY);
        let mut temp = vec![0; order.len()];
        quarters(&mut order, &mut temp, grain, &compare)?;
    }

    move_rows(items, &mut order);
    Ok(())
}

fn move_rows<T>(items: &mut [T], order: &mut [u32]) {
    // Follow the destination-to-source cycles, marking each completed slot
    // as a fixed point. This only moves records after every comparison passed.
    for start in 0..items.len() {
        let mut at = start;
        loop {
            let source = order[at] as usize;
            order[at] = at as u32;
            if source == start {
                break;
            }
            items.swap(at, source);
            at = source;
        }
    }
}

// JDK 17 uses the same cutoff for object-sort leaves and for the
// independent merge tasks. Splits at tied pivots are observable even
// with a total comparator.
const MIN_GRANULARITY: usize = 8192;

fn lower_bound(other: &[u32], pivot: u32, cmp: &impl Fn(u32, u32) -> i32) -> usize {
    let (mut lo, mut hi) = (0, other.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if cmp(pivot, other[mid]) <= 0 {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

fn split_merge(
    left: &[u32],
    right: &[u32],
    out: &mut [u32],
    grain: usize,
    cmp: &impl Fn(u32, u32) -> i32,
) {
    debug_assert_eq!(left.len() + right.len(), out.len());
    if left.len().max(right.len()) > grain {
        // Both branches use a lower bound even when the pivot comes
        // from the right run. Preserve operand order for legacy comparators.
        let (l, r) = if left.len() >= right.len() {
            let mid = left.len() / 2;
            (mid, lower_bound(right, left[mid], cmp))
        } else {
            let mid = right.len() / 2;
            (lower_bound(left, right[mid], cmp), mid)
        };
        let (a, b) = out.split_at_mut(l + r);
        split_merge(&left[..l], &right[..r], a, grain, cmp);
        split_merge(&left[l..], &right[r..], b, grain, cmp);
        return;
    }

    let (mut a, mut b) = (0, 0);
    while a < left.len() && b < right.len() {
        if cmp(left[a], right[b]) <= 0 {
            out[a + b] = left[a];
            a += 1;
        } else {
            out[a + b] = right[b];
            b += 1;
        }
    }
    out[a + b..].copy_from_slice(if a < left.len() {
        &left[a..]
    } else {
        &right[b..]
    });
}

fn quarters(
    order: &mut [u32],
    temp: &mut [u32],
    grain: usize,
    cmp: &impl Fn(u32, u32) -> i32,
) -> Result<(), SortingError> {
    if order.len() <= grain {
        return leaf(order, cmp);
    }
    let half = order.len() / 2;
    let quarter = half / 2;
    // The third run has exactly the same length as the first. All
    // remaining elements on the right belong to the fourth run.
    let (l, r) = order.split_at_mut(half);
    let (a, b) = temp.split_at_mut(half);
    for (part, dest) in [(l, &mut *a), (r, &mut *b)] {
        let (first, second) = part.split_at_mut(quarter);
        let (x, y) = dest.split_at_mut(quarter);
        quarters(first, x, grain, cmp)?;
        quarters(second, y, grain, cmp)?;
        split_merge(first, second, dest, grain, cmp);
    }
    split_merge(a, b, order, grain, cmp);
    Ok(())
}

fn leaf(order: &mut [u32], compare: &impl Fn(u32, u32) -> i32) -> Result<(), SortingError> {
    let mut runs = Runs {
        lengths: Vec::new(),
        scratch: Vec::new(),
        threshold: GALLOP,
    };
    let mut start = 0;
    let mut minimum = order.len();
    let mut round_up = false;
    while minimum >= MIN_MERGE {
        round_up |= !minimum.is_multiple_of(2);
        minimum /= 2;
    }
    minimum += usize::from(round_up);
    while start < order.len() {
        let length = next_run(&mut order[start..], minimum, compare);
        runs.lengths.push(length);
        start += length;
        runs.collapse(&mut order[..start], compare, false)?;
    }
    runs.collapse(order, compare, true)
}

fn next_run(a: &mut [u32], minimum: usize, cmp: &impl Fn(u32, u32) -> i32) -> usize {
    if a.len() < 2 {
        return a.len();
    }
    let descending = cmp(a[1], a[0]) < 0;
    let mut end = 2;
    while end < a.len() && (cmp(a[end], a[end - 1]) < 0) == descending {
        end += 1;
    }
    if descending {
        a[..end].reverse();
    }
    // Extend short runs by stable binary insertion.
    while end < minimum.min(a.len()) {
        let mut lo = 0;
        let mut hi = end;
        while lo < hi {
            let mid = (lo + hi) / 2;
            if cmp(a[end], a[mid]) < 0 {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        a[lo..=end].rotate_right(1);
        end += 1;
    }
    end
}

struct Runs {
    lengths: Vec<usize>,
    scratch: Vec<u32>,
    threshold: usize,
}

impl Runs {
    fn collapse(
        &mut self,
        a: &mut [u32],
        cmp: &impl Fn(u32, u32) -> i32,
        finish: bool,
    ) -> Result<(), SortingError> {
        let sizes = &mut self.lengths;
        while sizes.len() >= 2 {
            let top = sizes.len() - 1;
            // Keep lengths decreasing. In each of the top two triples, the
            // oldest run must be longer than both successors combined.
            let unbalanced = (top >= 2 && sizes[top - 2] <= sizes[top - 1] + sizes[top])
                || (top >= 3 && sizes[top - 3] <= sizes[top - 2] + sizes[top - 1]);
            if !finish && !unbalanced && sizes[top - 1] > sizes[top] {
                break;
            }
            let older = (finish || unbalanced) && top >= 2 && sizes[top - 2] < sizes[top];
            let (end, i) = if older {
                (a.len() - sizes[top], top - 2)
            } else {
                (a.len(), top - 1)
            };
            let middle = end - sizes[i + 1];
            let start = middle - sizes[i];
            sizes[i] += sizes.remove(i + 1);

            // Skip a prefix and suffix already in place. The left run wins
            // ties, including when the merge proceeds from the right.
            let lo = start + boundary(&a[start..middle], false, |x| cmp(a[middle], x) >= 0);
            if lo == middle {
                continue;
            }
            let hi = middle + boundary(&a[middle..end], true, |x| cmp(a[middle - 1], x) > 0);
            if hi == middle {
                continue;
            }
            self.scratch.clear();
            self.scratch.extend_from_slice(&a[lo..hi]);
            let (left, right) = self.scratch.split_at(middle - lo);
            let mut merge = Merge {
                left,
                right,
                out: &mut a[lo..hi],
                backward: left.len() > right.len(),
            };
            merge.run(cmp, &mut self.threshold)?;
        }
        Ok(())
    }
}

// Locate the first false predicate. Probe distances 0, 1, 3, 7, ... from
// the specified end, then bisect the bracket in original index order.
fn boundary(run: &[u32], from_end: bool, before: impl Fn(u32) -> bool) -> usize {
    let (mut lo, mut hi) = (0, run.len());
    let mut distance = 0;
    while distance < run.len() {
        let i = if from_end {
            run.len() - 1 - distance
        } else {
            distance
        };
        let passed = before(run[i]);
        if passed {
            lo = i + 1;
        } else {
            hi = i;
        }
        if passed == from_end {
            break;
        }
        distance = 2 * distance + 1;
    }
    while lo < hi {
        let mid = (lo + hi) / 2;
        if before(run[mid]) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

struct Merge<'a> {
    left: &'a [u32],
    right: &'a [u32],
    out: &'a mut [u32],
    backward: bool,
}

impl Merge<'_> {
    fn head(&self, run: &[u32]) -> u32 {
        run[if self.backward { run.len() - 1 } else { 0 }]
    }

    fn take(&mut self, left: bool, n: usize) {
        let remaining = self.left.len() + self.right.len();
        let src = if left {
            &mut self.left
        } else {
            &mut self.right
        };
        let dest = if self.backward {
            remaining - n
        } else {
            self.out.len() - remaining
        };
        let chunk;
        if self.backward {
            (*src, chunk) = src.split_at(src.len() - n);
        } else {
            (chunk, *src) = src.split_at(n);
        }
        self.out[dest..dest + n].copy_from_slice(chunk);
    }

    fn ready_to_finish(&self) -> bool {
        if self.backward {
            self.left.is_empty() || self.right.len() <= 1
        } else {
            self.right.is_empty() || self.left.len() <= 1
        }
    }

    fn run(
        &mut self,
        cmp: &impl Fn(u32, u32) -> i32,
        threshold: &mut usize,
    ) -> Result<(), SortingError> {
        // At the trimmed ends the first element must come from the longer
        // run, and at least one element of the shorter run must remain last.
        self.take(self.backward, 1);
        let mut trigger = *threshold;
        'merging: while !self.ready_to_finish() {
            let mut streak = 0;
            let mut previous = false;
            while streak < trigger {
                let right_first = cmp(self.head(self.right), self.head(self.left)) < 0;
                let take_left = right_first == self.backward;
                streak = if previous == take_left { streak + 1 } else { 1 };
                previous = take_left;
                self.take(take_left, 1);
                if self.ready_to_finish() {
                    break 'merging;
                }
            }

            // Successful batches lower the threshold carried between merges.
            loop {
                let key = self.head(self.right);
                let split = boundary(self.left, self.backward, |x| cmp(key, x) >= 0);
                let left_count = if self.backward {
                    self.left.len() - split
                } else {
                    split
                };
                self.take(true, left_count);
                if self.ready_to_finish() {
                    break 'merging;
                }
                self.take(false, 1);
                if self.ready_to_finish() {
                    break 'merging;
                }

                let key = self.head(self.left);
                let split = boundary(self.right, self.backward, |x| cmp(key, x) > 0);
                let right_count = if self.backward {
                    self.right.len() - split
                } else {
                    split
                };
                self.take(false, right_count);
                if self.ready_to_finish() {
                    break 'merging;
                }
                self.take(true, 1);
                if self.ready_to_finish() {
                    break 'merging;
                }

                trigger = trigger.saturating_sub(1);
                if left_count.max(right_count) < GALLOP {
                    break;
                }
            }
            trigger += 2;
        }
        *threshold = trigger.max(1);
        let (short, long) = if self.backward {
            (self.right.len(), self.left.len())
        } else {
            (self.left.len(), self.right.len())
        };
        if short == 0 {
            return Err(SortingError::IllegalArgumentException(
                "Comparison method violates its general contract!",
            ));
        }
        self.take(self.backward, long);
        self.take(!self.backward, short);
        Ok(())
    }
}
