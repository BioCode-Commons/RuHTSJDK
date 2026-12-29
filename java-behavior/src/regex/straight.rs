// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// With at most one repeated test in a straight sequence, a full ASCII
// match fixes all positions. Capture offsets can be computed once.
use crate::regex::{program::*, Pattern};

#[derive(Clone, Debug)]
pub(crate) struct Straight {
    prefix: Vec<u128>,
    suffix: Vec<u128>,
    run: u128,
    min: usize,
    max: usize,
    spans: Vec<(usize, usize)>,
    optional: Vec<Vec<u128>>,
}
impl Straight {
    pub(crate) fn build(p: &Pattern) -> Option<Self> {
        let mut result = Self {
            prefix: vec![],
            suffix: vec![],
            run: 0,
            min: 0,
            max: 0,
            spans: vec![],
            optional: vec![],
        };
        let mut opens = Vec::new();
        let mut split = false;
        let mut offset = 0;
        let mut i = 0;
        while i < p.code.len() {
            match p.code[i] {
                Op::One(..) => {
                    if split {
                        result.suffix.push(p.masks[i]);
                    } else {
                        result.prefix.push(p.masks[i]);
                    }
                    offset += 1;
                }
                Op::Loop(q, 3)
                    if !split
                        && q.capture == 0
                        && q.mode != Mode::Keep
                        && matches!(p.code[i + 1], Op::One(..)) =>
                {
                    result.min = q.min;
                    result.max = q.max;
                    result.run = p.masks[i + 1];
                    split = true;
                    offset += 1;
                    i += 2;
                }
                Op::Loop(q, len)
                    if q.optional()
                        && q.group
                        && q.mode == Mode::Greedy
                        && opens.is_empty()
                        && result.optional.is_empty()
                        && matches!(&p.code[i + len..], [] | [Op::Edge('$' | 'Z' | 'z', _)]) =>
                {
                    // The first fixed test after a run must force its end,
                    // independently of which optional arm is taken.
                    if split && result.run & result.suffix.first()? != 0 {
                        return None;
                    }
                    let end = i + len - 2;
                    if !matches!(p.code[i + 1], Op::Open)
                        || !matches!(p.code[end], Op::Close(a,_) if a == p.groups)
                    {
                        return None;
                    }
                    let mut arm = i + 2;
                    while let Op::Branch(d) = p.code[arm] {
                        let next = arm + d;
                        if !matches!(p.code[next-1],Op::Skip(n) if next-1+n==end) {
                            return None;
                        }
                        result.optional.push(tests(p, arm + 1, next - 1)?);
                        arm = next;
                    }
                    result.optional.push(tests(p, arm, end)?);
                    result.spans.truncate(p.groups - 1);
                    i += len - 1;
                }
                Op::Edge('^' | 'A', f) if i == 0 && f & M == 0 => (),
                Op::Edge('$' | 'Z' | 'z', _) if i + 1 == p.code.len() => (),
                Op::Open => opens.push(offset),
                Op::Close(a, b) => {
                    let start = opens.pop()?;
                    result.spans.resize(p.groups, (0, 0));
                    result.spans[a - 1..b - 1].fill((start, offset));
                }
                _ => return None,
            }
            i += 1;
        }
        Some(result)
    }
    pub(crate) fn captures<'a>(&self, s: &'a str) -> Option<Vec<Option<&'a str>>> {
        let bytes = s.as_bytes();
        let tail = s.len();
        if !self.optional.is_empty() {
            for arm in &self.optional {
                if let Some(start) = s.len().checked_sub(arm.len()) {
                    if accepts(arm, &bytes[start..]) {
                        if let Some(mut out) = self.fixed(s, start) {
                            out.push(Some(&s[start..]));
                            return Some(out);
                        }
                    }
                }
            }
        }
        let mut out = self.fixed(s, tail)?;
        if !self.optional.is_empty() {
            out.push(None);
        }
        Some(out)
    }
    fn fixed<'a>(&self, s: &'a str, tail: usize) -> Option<Vec<Option<&'a str>>> {
        let a = self.prefix.len();
        let b = tail.checked_sub(self.suffix.len())?;
        let n = b.checked_sub(a)?;
        if n < self.min || n > self.max {
            return None;
        }
        let bytes = s.as_bytes();
        if !accepts(&self.prefix, bytes)
            || !accepts(&self.suffix, &bytes[b..])
            || !bytes[a..b].iter().all(|c| self.run & (1u128 << c) != 0)
        {
            return None;
        }
        let at = |i| if i <= a { i } else { i - 1 + n };
        let mut out =
            Vec::with_capacity(self.spans.len() + 1 + usize::from(!self.optional.is_empty()));
        out.push(Some(s));
        for &(start, end) in &self.spans {
            out.push(Some(&s[at(start)..at(end)]));
        }
        Some(out)
    }
}

fn tests(p: &Pattern, start: usize, end: usize) -> Option<Vec<u128>> {
    if !p
        .code
        .get(start..end)?
        .iter()
        .all(|op| matches!(op, Op::One(..)))
    {
        return None;
    }
    Some(p.masks[start..end].to_vec())
}
fn accepts(masks: &[u128], bytes: &[u8]) -> bool {
    masks.iter().zip(bytes).all(|(m, c)| m & (1u128 << c) != 0)
}
