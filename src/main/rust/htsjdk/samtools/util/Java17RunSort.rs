//! Sequential object sorting for JDK 17 compatibility.
//!
//! A wrapping comparison can be non-transitive, so run detection, the order
//! of operands, binary-search midpoints and even galloping affect the result.
//! Keep this path separate from the native sort for total comparators.

use super::SortingError;

const MIN_MERGE: usize = 32;
const GALLOP: usize = 7;

pub(super) fn sort<T>(
    items: &mut [T],
    comparator: &impl Fn(&T, &T) -> i32,
) -> Result<(), SortingError> {
    if items.len() < 2 {
        return Ok(());
    }
    // SortingCollection caps each run at i32::MAX entries. Work on indices
    // to support non-Clone records and leave them untouched on rejection.
    let mut order: Vec<u32> = (0..items.len() as u32).collect();
    let compare = |a: u32, b: u32| comparator(&items[a as usize], &items[b as usize]);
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
        let length = next_run(&mut order[start..], minimum, &compare);
        runs.lengths.push(length);
        start += length;
        runs.collapse(&mut order[..start], &compare, false)?;
    }
    runs.collapse(&mut order, &compare, true)?;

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
    Ok(())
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
