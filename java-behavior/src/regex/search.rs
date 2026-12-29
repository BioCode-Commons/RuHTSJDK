// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// Model 3–5. A path is a chain of open regions inside a chronological
// log. Choices save just a cursor. Closing a region can erase its history
// while retaining its writes, or leave reversible writes for a later retry.
mod history;
use crate::regex::{chars::fold, input::Input, program::*, property::vertical, Failure, Pattern, Spans};
use std::ops::ControlFlow;
type Span = Option<(usize, usize)>;
#[derive(Clone, Copy, Default)]
struct Cursor {
    pc: usize,
    pos: usize,
    parent: usize,
    count: usize,
}
#[derive(Clone, Copy)]
enum Record {
    Shorter(Cursor, usize),
    Farther(Cursor, usize),
    Stop(Cursor, usize),
    // On failure, remember this position for this unbounded repeat (nested).
    StopAndMark(Cursor, usize),
    Retry(Cursor),
    Frame(Cursor),
    Undo(usize, Span),
    Together(usize, usize, Span),
    // GCP10,42. Reassert the last extra span only on success.
    Prefer(usize, Span),
}
use Record::*;
// High count bit marks a deferred attempt to extend a reluctant repeat.
const FORCE: usize = 1 << (usize::BITS - 1);
pub(crate) struct Search<'a, 't> {
    re: &'a Pattern,
    pub(crate) s: Input<'t>,
    log: Vec<Record>,
    pub(crate) groups: Spans,
    // Lazily reset one word at a time between successive finds.
    seen: Vec<(usize, u64)>,
    epoch: usize,
    previous: usize,
    last: usize,
    steps: usize,
}
impl<'a, 't> Search<'a, 't> {
    pub(crate) fn new(re: &'a Pattern, text: &'t str) -> Self {
        Self {
            re,
            s: Input::new(text),
            log: Vec::with_capacity(if re.code.len() > 8 { 16 } else { 0 }),
            groups: vec![None; re.groups + 1],
            seen: Default::default(),
            epoch: 1,
            previous: 0,
            last: 0,
            steps: 0,
        }
    }
    // ESC25–31, CAS36–40, BRF. Compare one code point per recorded unit.
    fn reference(&self, n: usize, p: usize, f: u8) -> Result<Option<usize>, Failure> {
        let Some(&Some((a, b))) = self.groups.get(n) else {
            return Ok(None);
        };
        let end = p + (b - a);
        if end > self.s.len {
            return Ok(None);
        }
        if f & I == 0 {
            return Ok((0..b - a)
                .all(|i| self.s.unit(a + i) == self.s.unit(p + i))
                .then_some(end));
        }
        let (mut i, mut j) = (a, p);
        for _ in a..b {
            if i >= self.s.len || j >= self.s.len {
                return Err(self.s.bounds());
            }
            if fold(self.s.at(i), f) != fold(self.s.at(j), f) {
                return Ok(None);
            }
            i = self.s.next(i);
            j = self.s.next(j)
        }
        Ok(Some(end))
    }
    pub(crate) fn run(&mut self, start: usize, full: bool) -> Result<bool, Failure> {
        let mut cur = Cursor {
            pos: start,
            ..Cursor::default()
        };
        let code = &self.re.code;
        let history_limit = self.s.len.saturating_mul(32).max(16384);
        self.log.clear();
        loop {
            self.steps += 1;
            if self.log.len() > history_limit - 8 {
                return Err(Failure::own("match history exceeds space limit"));
            }
            if self.steps > 20_000_000usize.saturating_add(self.s.len.saturating_mul(500)) {
                return Err(Failure::own("search work limit"));
            }
            let Cursor {
                pc,
                pos,
                parent,
                count,
            } = cur;
            cur.pc += 1;
            cur.count = 0;
            let mut good = true;
            match code.get(pc).copied() {
                None => {
                    if !full || pos == self.s.len {
                        self.finish(0);
                        self.groups[0] = Some((start, pos));
                        return Ok(true);
                    }
                    good = false
                }
                Some(Op::One(t, f)) => {
                    let x = self.s.at(pos);
                    good = if x < 128 {
                        self.re.masks[pc] & (1u128 << x) != 0
                    } else {
                        pos < self.s.len && self.re.accepts(t, x, f)
                    };
                    if good {
                        cur.pos += 1 + usize::from(x > 65535)
                    }
                }
                Some(Op::FallibleClass(k, f)) => {
                    let x = self.s.at(pos);
                    good = pos < self.s.len
                        && self.re.member(k, x, f).ok_or_else(|| Failure {
                            class: "java.lang.NullPointerException",
                            message: String::new(),
                        })?;
                    if good {
                        cur.pos += 1 + usize::from(x > 65535)
                    }
                }
                Some(Op::Line) => {
                    let x = self.s.unit(pos);
                    good = vertical(x);
                    cur.pos += 1;
                    if x == 13 && self.s.unit(pos + 1) == 10 {
                        self.log.push(Retry(cur));
                        cur.pos += 1
                    }
                }
                Some(Op::Cluster) => {
                    good = pos < self.s.len;
                    if good {
                        cur.pos = self.s.cluster_end(pos)
                    }
                }
                Some(Op::Edge(c, f)) => good = self.s.edge(c, f, pos, self.previous, self.last)?,
                Some(Op::Ref(n, f)) => {
                    if let Some(end) = self.reference(n, pos, f)? {
                        cur.pos = end
                    } else {
                        good = false
                    }
                }
                Some(Op::Skip(n)) => cur.pc = pc + n,
                Some(Op::Branch(n)) => self.log.push(Retry(Cursor { pc: pc + n, ..cur })),
                Some(Op::Open) => {
                    cur.parent = self.log.len();
                    self.log.push(Frame(Cursor {
                        pc,
                        pos,
                        parent,
                        count: 0,
                    }))
                }
                Some(Op::Close(n, limit)) => {
                    let frame = self.frame(parent);
                    cur.parent = frame.parent;
                    if limit == n + 1 {
                        self.write(n, frame.pos, pos)
                    } else if !self.re.compact || self.groups[n] != Some((frame.pos, pos)) {
                        self.log.push(Together(n, limit, self.groups[n]));
                        self.groups[n..limit].fill(Some((frame.pos, pos)))
                    }
                }
                Some(Op::Check(probe, len)) => {
                    cur.parent = self.log.len();
                    self.log.push(Frame(Cursor {
                        pc,
                        pos,
                        parent,
                        count: 0,
                    }));
                    if matches!(probe, Probe::Ahead(true) | Probe::Behind(true, ..)) {
                        self.log.push(Retry(Cursor {
                            pc: pc + len,
                            pos,
                            parent,
                            count: 0,
                        }))
                    }
                    if let Probe::Behind(_, min, max, wide) = probe {
                        if let Some((mut a, b)) = self.s.behind(pos, min, max, wide) {
                            // A failed first character cannot leave a capture or an
                            // assertion result. Skip those distances without a retry.
                            if a < self.s.len
                                && self.s.text.len() == self.s.len
                                && matches!(code[cur.pc], Op::One(..))
                            {
                                let mask = self.re.masks[cur.pc];
                                while a > b && mask & (1u128 << self.s.text.as_bytes()[a]) == 0 {
                                    a -= 1
                                }
                                if a == b && mask & (1u128 << self.s.text.as_bytes()[a]) == 0 {
                                    good = false
                                }
                            }
                            if a > b {
                                self.log.push(Farther(Cursor { pos: a, ..cur }, b))
                            }
                            cur.pos = a
                        } else {
                            good = false;
                        }
                    }
                }
                Some(Op::Checked) => {
                    let frame = self.frame(parent);
                    if let Op::Check(probe, _) = code[frame.pc] {
                        if matches!(probe, Probe::Behind(..)) && pos != frame.pos {
                            good = false
                        } else {
                            self.finish(parent);
                            cur.parent = frame.parent;
                            if !matches!(probe, Probe::Behind(..)) {
                                self.last = pos
                            }
                            if !matches!(probe, Probe::Atomic) {
                                cur.pos = frame.pos
                            }
                            good = !matches!(probe, Probe::Behind(true, ..) | Probe::Ahead(true))
                        }
                    }
                }
                Some(Op::Loop(q, len)) => {
                    if len == 3
                        && q.commit
                        && q.mode == Mode::Greedy
                        && self.s.text.len() == self.s.len
                        && matches!(code[pc + 1], Op::One(..))
                    {
                        let bytes = self.s.text.as_bytes();
                        let mask = self.re.masks[pc + 1];
                        let mut end = pos;
                        let limit = self.s.len.min(pos + q.max);
                        while end < limit && mask & (1u128 << bytes[end]) != 0 {
                            end += 1
                        }
                        if end != pos && !q.scalar {
                            self.last = end
                        }
                        if end - pos < q.min {
                            good = false
                        } else {
                            cur.pc = pc + 3;
                            cur.pos = end;
                            if end > pos {
                                if q.capture != 0 {
                                    if q.min == 0 {
                                        self.log.push(Retry(Cursor { pos, ..cur }))
                                    }
                                    self.log.push(Undo(q.capture, self.groups[q.capture]));
                                }
                                self.shorter(cur, pos + q.min.max(usize::from(q.capture != 0)), q);
                            }
                        }
                    } else if self.re.masks[pc] != 0 && self.s.text.len() == self.s.len {
                        // Possessive single-test rounds (GCP18,38). Keep the
                        // final capture even when too few rounds succeeded.
                        let bytes = self.s.text.as_bytes();
                        let mask = self.re.masks[pc];
                        let limit = self.s.len.min(pos + q.max);
                        while cur.pos < limit && mask & (1u128 << bytes[cur.pos]) != 0 {
                            cur.pos += 1
                        }
                        if cur.pos > pos {
                            self.last = cur.pos;
                            if let Op::Close(a, b) = code[pc + len - 2] {
                                self.groups[a..b].fill(Some((cur.pos - 1, cur.pos)));
                            }
                        }
                        good = cur.pos - pos >= q.min;
                        cur.pc = pc + len;
                    } else if len == 2 && q.commit && (q.mode != Mode::Lazy || q.min == q.max) {
                        // nullable-loops. A reluctant extra must leave its
                        // end for a later grapheme test on a failed path.
                        if q.min > 0 && q.capture != 0 {
                            self.write(q.capture, pos, pos)
                        }
                        if q.min > 0 || q.max > 0 && q.mode != Mode::Lazy {
                            self.last = pos
                        }
                        cur.pc = pc + len;
                        continue;
                    } else {
                        let n = count & !FORCE;
                        // pairs-in-group. At a new stride the abandoned
                        // run no longer reasserts its previous capture.
                        let prefer = if q.mode == Mode::Greedy && n > q.min && count & FORCE == 0 {
                            q.capture
                        } else {
                            0
                        };
                        let memo = q.memo != 0 && n >= q.min && n > 0;
                        if n >= q.max
                            || memo && {
                                let (i, m) = self.bit(q.memo, pos);
                                self.seen
                                    .get(i)
                                    .is_some_and(|&(epoch, x)| epoch == self.epoch && x & m != 0)
                            }
                        {
                            if prefer != 0 {
                                self.log.push(Prefer(prefer, self.groups[prefer]))
                            }
                            cur.pc = pc + len
                        } else if n >= q.min && q.mode == Mode::Lazy && count & FORCE == 0 {
                            self.log.push(Retry(Cursor {
                                pc,
                                count: n | FORCE,
                                ..cur
                            }));
                            cur.pc = pc + len
                        } else {
                            if n >= q.min && q.mode != Mode::Lazy {
                                // Memoized bodies have choices, so the repeated
                                // group's capture is written by its own close.
                                let exit = Cursor {
                                    pc: pc + len,
                                    ..cur
                                };
                                self.log.push(if memo {
                                    StopAndMark(exit, q.memo)
                                } else {
                                    Stop(exit, prefer)
                                });
                            }
                            cur.parent = self.log.len();
                            self.log.push(Frame(Cursor {
                                pc,
                                pos,
                                parent,
                                count: n | (count & FORCE),
                            }))
                        }
                    }
                }
                Some(Op::Again(back)) => {
                    let frame = self.frame(parent);
                    let n = frame.count & !FORCE;
                    if let Op::Loop(q, _) = code[pc - back] {
                        cur.parent = frame.parent;
                        let empty = frame.pos == pos;
                        // answers/strides and empty. An ordinary group retries a
                        // changed length. An atomic body accepts a new consuming
                        // length immediately, but may retry a transition to empty.
                        let extra = n >= q.min;
                        let changed = q.commit
                            && q.mode == Mode::Greedy
                            && n > q.min
                            && frame.count & FORCE == 0
                            && matches!(
                                self.log.get(parent.wrapping_sub(2 + usize::from(q.capture != 0))),
                                Some(Stop(c, _)) if c.pc == pc + 1 && frame.pos - c.pos != pos - frame.pos
                            );
                        // enum-atomic. A change to another consuming
                        // length begins a fresh run after this round.
                        let restart = changed && !q.group && !empty;
                        let changed = changed && !restart;
                        if q.commit {
                            // A zero-length extra terminates a greedy run. Do not
                            // retry the same suffix after its side effects (GRB).
                            let drop_stop = extra
                                && (q.mode == Mode::Keep
                                    // stride-captures and atomic-resets. A
                                    // failed changed-length retry can leave
                                    // writes for the original stopping point.
                                    // probe-repeats. This also applies when
                                    // an atomic run changes to empty.
                                    || changed && self.re.compact
                                    || !changed && empty && q.mode == Mode::Greedy && !q.optional());
                            self.finish(parent - usize::from(drop_stop));
                            if !q.scalar {
                                self.last = pos;
                            }
                            if changed {
                                cur.pc = pc - back;
                                cur.pos = frame.pos;
                                // answers/atomic-lengths. An empty atomic
                                // round spends one count even when its
                                // writes enable another consumption.
                                cur.count = (n + usize::from(!q.group)) | FORCE;
                                continue;
                            }
                            if q.capture != 0 && (!empty || !extra) {
                                self.write(q.capture, frame.pos, pos);
                            }
                        }
                        // Retain failure marks even on empty extensions (long).
                        if empty && !q.commit && q.memo == 0 && self.re.compact {
                            self.collapse_empty(parent, extra && q.mode == Mode::Greedy, pos);
                        }
                        if empty && q.commit && q.mode == Mode::Lazy && extra && !q.optional() {
                            good = false
                        }
                        if !empty || q.commit && !extra {
                            cur.pc = pc - back;
                            // In a state-independent body, repeating the same
                            // required empty round cannot change the next test.
                            cur.count = if restart {
                                (n + 1) | FORCE
                            } else if empty && self.re.compact {
                                q.min
                            } else {
                                n + 1
                            };
                        }
                    }
                }
            }
            if !good {
                let Some(retry) = self.retry() else {
                    return Ok(false);
                };
                cur = retry;
            }
        }
    }
}

impl Pattern {
    pub(crate) fn visit(
        &self,
        input: &str,
        mut hit: impl FnMut(&Spans) -> Result<ControlFlow<()>, Failure>,
    ) -> Result<(), Failure> {
        let mut search = Search::new(self, input);
        let mut p = 0;
        while p <= search.s.len && self.minimum <= search.s.len - p {
            if search.run(p, false)? {
                let end = search.groups[0].map_or(p, |v| v.1);
                if hit(&search.groups)?.is_break() {
                    break;
                }
                search.groups.fill(None);
                search.epoch += 1;
                search.previous = end;
                search.last = end;
                p = end + usize::from(end == p);
            } else {
                p = if self.wide { search.s.next(p) } else { p + 1 }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod space {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn match_storage() {
        // Count reserved heap payload, including unused vector capacity.
        let nested = format!("{}a{}", "(?:".repeat(200), ")*".repeat(200));
        let captures = format!("{}a{}", "(".repeat(200), ")*".repeat(200));
        for expr in [
            "(a|aa)*b",
            "(a?)*",
            "(?:a|aa)+b",
            "(.|x)*",
            &nested,
            &captures,
        ] {
            let pattern = Pattern::compile(expr).unwrap();
            for text in ["a".repeat(254), "😀".repeat(254)] {
                let mut search = Search::new(&pattern, &text);
                search.run(0, true).unwrap();
                let bytes = search.log.capacity() * size_of::<Record>()
                    + search.groups.capacity() * size_of::<Span>()
                    + search.seen.capacity() * size_of::<(usize, u64)>()
                    + search.s.storage();
                eprintln!(
                    "{} chars in expression, {} units, {bytes} bytes",
                    expr.len(),
                    search.s.len
                );
                assert!(bytes < 1024 * 1024);
            }
        }
        assert!(size_of::<Record>() <= 48);
    }
}
