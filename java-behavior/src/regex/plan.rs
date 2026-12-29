// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// Properties of a finished expression. Compute these after width checks
// so that simplifying execution cannot change a look-behind diagnostic.
use crate::regex::{program::*, Pattern};

impl Pattern {
    pub(crate) fn plan(&mut self) {
        let mut commits = Vec::new();
        let mut written = vec![false; self.groups + 1];
        let mut sensitive = false;
        let mut refs = false;
        let mut memo = 0;
        for (i, op) in self.code.iter().enumerate() {
            while commits.last() == Some(&i) {
                commits.pop();
            }
            match *op {
                Op::Check(_, len) => commits.push(i + len),
                Op::Loop(q, len) if q.commit => {
                    if q.capture != 0 && !commits.is_empty() {
                        written[q.capture] = true;
                    }
                    commits.push(i + len);
                }
                Op::Close(a, b) if !commits.is_empty() => written[a..b].fill(true),
                Op::Ref(..) => refs = true,
                // answers/pair-steps and literal-advance. An escaped
                // supplementary literal in a run leaves unit steps.
                Op::One(Test::Literal(x), f) if f & RUN == 0 => {
                    // b-escapes and split-output. Isolated surrogate
                    // predicates advance over a whole pair after a miss.
                    self.wide |= matches!(x, 0xd800..=0xdfff | 0x10000..)
                        || crate::regex::chars::folded_letter(x, f);
                }
                Op::Edge('g', _) | Op::FallibleClass(..) => sensitive = true,
                _ => (),
            }
        }
        // GCP73, round 5 seeds. A mandatory unset reference
        // makes every path fail. Avoid enumerating a pure prefix.
        if refs && !sensitive {
            if let Some(reference) = self.unset_required() {
                self.code.clear();
                self.code.push(reference);
            }
        }
        // nested, long. Capture-dependent paths cannot share failures.
        if !refs {
            // nullable-loops. A repeated independent probe does not
            // hide loops inside it. Only ordinary enclosing group
            // repeats make the inner loop ineligible.
            let mut group_end = 0;
            for (pc, op) in self.code.iter_mut().enumerate() {
                if pc < group_end {
                    continue;
                }
                if let Op::Loop(q, len) = op {
                    if q.max == MAX && !q.commit && q.mode == Mode::Greedy {
                        memo += 1;
                        q.memo = memo;
                    }
                    if q.group {
                        group_end = pc + *len;
                    }
                }
            }
        }
        let leaks = written.contains(&true);
        self.compact = !leaks && !refs && !sensitive;
        self.masks = self
            .code
            .iter()
            .map(|op| {
                if let Op::One(t, f) = *op {
                    self.mask(t, f)
                } else {
                    0
                }
            })
            .collect();
        // Round 2 long. In a pair of single-character alternatives
        // reaching the same continuation, a second visit is redundant
        // unless a previous attempt can change a decision or a later write.
        if !sensitive
            && !(leaks && memo > 0)
            && !self
                .code
                .iter()
                .any(|op| matches!(*op, Op::Ref(n,_) if written.get(n)==Some(&true)))
        {
            for (i, arm) in self.code.windows(4).enumerate() {
                if matches!(arm, [Op::Branch(3), Op::One(..), Op::Skip(2), Op::One(..)]) {
                    self.masks[i + 3] &= !self.masks[i + 1];
                }
            }
        }

        // In a possessive group the first successful arm ends the
        // round. A longer plain arm starting with a subset of the first
        // test can never win. Reuse the loop's unused ASCII mask.
        for (i, op) in self.code.iter().enumerate() {
            if let Op::Loop(q, len) = *op {
                if q.mode == Mode::Keep {
                    let body = &self.code[i + 1..i + len - 1];
                    self.masks[i] = match body {
                        [Op::Open, Op::One(..), Op::Close(..)] => self.masks[i + 2],
                        [Op::Open, Op::Branch(3), Op::One(..), Op::Skip(d), Op::One(..), rest @ .., Op::Close(..)]
                            if *d == len - 6
                                && rest.iter().all(|op| matches!(op, Op::One(..)))
                                && self.masks[i + 5] & !self.masks[i + 3] == 0 =>
                        {
                            self.masks[i + 3]
                        }
                        _ => 0,
                    };
                }
            }
        }
        self.straight = crate::regex::straight::Straight::build(self);
        if self.compact {
            self.merge_stars();
        }
        // A leading scan may skip distances failing the mandatory test
        // after a straight positive look-behind. Its captures are always
        // overwritten on a hit and cannot be read during the search.
        if !refs && !sensitive {
            if let [Op::Loop(_, 3), Op::One(..), Op::Again(_), Op::Check(Probe::Behind(false, ..), len), ..] =
                self.code.as_slice()
            {
                let end = 3 + len;
                if self.code[4..end - 1].iter().all(|op| match op {
                    Op::Open | Op::Close(..) | Op::One(..) | Op::Again(_) => true,
                    Op::Loop(q, 3) => !q.group && q.capture == 0,
                    _ => false,
                }) {
                    self.following = end;
                }
            }
        }
    }

    // Consider only mandatory top-level instructions. Count every
    // write within a skipped region as possible. A prior folded reference
    // could throw before the failure, so leave that prefix intact.
    fn unset_required(&self) -> Option<Op> {
        let mut defined = vec![false; self.groups + 1];
        let mut next = 0;
        for (pc, op) in self.code.iter().enumerate() {
            let required = pc >= next;
            match *op {
                Op::Branch(_) if required => return None,
                Op::Check(_, len) => next = next.max(pc + len),
                Op::Loop(q, len) => {
                    next = next.max(pc + len);
                    defined[q.capture] = true;
                }
                Op::Close(a, b) => defined[a..b].fill(true),
                Op::Ref(n, _) if required && defined.get(n) != Some(&true) => return Some(*op),
                Op::Ref(_, f) if f & I != 0 => return None,
                _ => (),
            }
        }
        None
    }

    // Round 2 bounds. Repeating a greedy single-test star gives the
    // same first visit to each end. Jump past redundant layers on both
    // entry and exit. Keep instruction numbers stable for nearby jumps.
    fn merge_stars(&mut self) {
        let mut inner = None;
        for i in (0..self.code.len()).rev() {
            let Op::Loop(q, len) = self.code[i] else {
                continue;
            };
            if q.min != 0 || q.max != MAX || q.capture != 0 || q.mode != Mode::Greedy {
                continue;
            }
            if len == 3 && matches!(self.code[i + 1], Op::One(..)) {
                inner = Some((i, i + len, i));
            } else if let Some((a, b, wrapper)) = inner {
                if wrapper == i + 1 && i + len == b + (a - i) {
                    inner = Some((a, b, i));
                    self.code[i] = Op::Skip(a - i);
                    self.code[b] = Op::Skip(i + len - b);
                }
            }
        }
    }
}
