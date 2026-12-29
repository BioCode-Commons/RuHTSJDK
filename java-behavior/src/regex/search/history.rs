// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// Roll back reversible changes up to the next choice, or discard choices
// within a successful independent body (GCP13–44, GCP60–63).
use super::*;
impl Search<'_, '_> {
    // Only failed extensions at top-level greedy loops need memo bits.
    pub(super) fn bit(&self, ip: usize, p: usize) -> (usize, u64) {
        let n = (ip - 1) * (self.s.len + 1) + p;
        (n >> 6, 1 << (n & 63))
    }
    pub(super) fn finish(&mut self, start: usize) {
        for event in self.log[start..].iter().rev() {
            if let Prefer(i, v) = *event {
                self.groups[i] = v
            }
        }
        self.log.truncate(start)
    }
    pub(super) fn write(&mut self, i: usize, a: usize, b: usize) {
        if self.re.compact && self.groups[i] == Some((a, b)) {
            return;
        }
        self.log.push(Undo(i, self.groups[i]));
        self.groups[i] = Some((a, b))
    }
    // Round 2 bounds. Empty nested stars can leave a triangle of frames
    // and retries with identical ends. Keep just the writes to reverse.
    // Away from EOF a pending branch may still consume, so require all
    // inner choices to have been exhausted or already collapsed.
    pub(super) fn collapse_empty(&mut self, parent: usize, stop: bool, pos: usize) {
        let undo = |r: &Record| matches!(r, Undo(..) | Together(..));
        if pos < self.s.len
            && self.log[parent..]
                .iter()
                .any(|r| !undo(r) && !matches!(r, Frame(_)))
        {
            return;
        }
        let mut to = parent - usize::from(stop);
        for from in parent + 1..self.log.len() {
            if undo(&self.log[from]) {
                self.log[to] = self.log[from];
                to += 1;
            }
        }
        self.log.truncate(to);
    }
    pub(super) fn frame(&self, i: usize) -> Cursor {
        match self.log[i] {
            Frame(x) => x,
            _ => Cursor::default(),
        }
    }
    // A run of one-unit tests can be represented by its two limits.
    // A single undo restores the span on abandoning the entire run.
    pub(super) fn shorter(&mut self, c: Cursor, floor: usize, q: Repeat) {
        let pos = c.pos;
        if pos > floor {
            // If the next test rejects every character in this run, no shorter
            // nonempty prefix can work. Closing a capture consumes no input.
            let mut j = if c.pc == 3 { self.re.following } else { c.pc };
            while matches!(self.re.code.get(j), Some(Op::Close(..))) {
                j += 1
            }
            // A required repeat also has to pass its first test.
            if matches!(self.re.code.get(j), Some(Op::Loop(next, _)) if next.min>0) {
                j += 1
            }
            if matches!(self.re.code.get(j), Some(Op::One(..))) {
                let mask = self.re.masks[j];
                if mask & self.re.masks[c.pc - 2] != 0 {
                    if let Some(k) = (floor..pos)
                        .rev()
                        .find(|&k| mask & (1u128 << self.s.text.as_bytes()[k]) != 0)
                    {
                        self.log.push(Shorter(Cursor { pos: k + 1, ..c }, floor));
                    }
                }
            } else if !self.absorbed(c.pc - 2, j) {
                self.log.push(Shorter(c, floor))
            }
        }
        if q.capture != 0 {
            let value = Some((pos - 1, pos));
            self.groups[q.capture] = value;
            if pos > floor || q.min == 0 {
                self.log.push(Prefer(q.capture, value))
            }
        }
    }
    // Giving up part of A+ cannot help before B* C if B includes
    // A and excludes C. The same end is forced by C on every retry.
    fn absorbed(&self, a: usize, b: usize) -> bool {
        self.re.compact
            && matches!(self.re.code.get(b..), Some([Op::Loop(q,3),Op::One(..),Op::Again(_),Op::One(..),..])
            if q.min==0 && q.max==MAX && q.commit && q.capture==0 &&
                self.re.masks[a] & !self.re.masks[b+1] == 0 &&
                self.re.masks[b+1] & self.re.masks[b+3] == 0)
    }
    pub(super) fn retry(&mut self) -> Option<Cursor> {
        loop {
            match self.log.pop() {
                Some(Together(n, end, v)) => self.groups[n..end].fill(v),
                Some(Undo(i, v)) => self.groups[i] = v,
                Some(StopAndMark(c, ip)) => {
                    let (i, m) = self.bit(ip, c.pos);
                    if self.seen.len() <= i {
                        self.seen.resize(i + 1, (0, 0))
                    }
                    let (epoch, word) = &mut self.seen[i];
                    if *epoch != self.epoch {
                        *epoch = self.epoch;
                        *word = 0
                    }
                    *word |= m;
                    return Some(c);
                }
                Some(Stop(c, i)) => {
                    if i != 0 {
                        self.log.push(Prefer(i, self.groups[i]))
                    }
                    return Some(c);
                }
                Some(Shorter(mut c, floor)) => {
                    if let Op::Loop(q, _) = self.re.code[c.pc - 3] {
                        c.pos -= 1;
                        self.shorter(c, floor, q);
                    }
                    return Some(c);
                }
                Some(Farther(mut c, b)) => {
                    let wide = matches!(
                        self.re.code[c.pc - 1],
                        Op::Check(Probe::Behind(_, _, _, true), _)
                    );
                    c.pos = if wide { self.s.prev(c.pos) } else { c.pos - 1 };
                    // backward-overflow. A scalar step can cross a
                    // unit limit when the signed maximum has wrapped.
                    if c.pos < b {
                        continue;
                    }
                    if c.pos > b {
                        self.log.push(Farther(c, b))
                    }
                    return Some(c);
                }
                Some(Retry(c)) => {
                    return Some(c);
                }
                Some(_) => (),
                None => return None,
            }
        }
    }
}
