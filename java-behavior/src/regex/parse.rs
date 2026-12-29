// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// Model 1. One level per open group. Branch destinations are filled at the close.
mod class;
mod escape;
mod modifiers;
use crate::regex::{program::*, Failure, Pattern};
const NO_MAX: &str = "Look-behind group does not have an obvious maximum length";
type Result<T> = std::result::Result<T, Failure>;
struct Reader<'a> {
    original: &'a str,
    chars: Vec<char>,
    p: usize,
    flags: u8,
    out: Pattern,
}
#[derive(Clone, Copy)]
enum Wrap {
    Group(usize),
    Probe(Probe),
}
struct Level {
    start: usize,
    arm: usize,
    flags: u8,
    kind: Wrap,
    prior: Option<Width>,
    seq: Width,
    jumps: Vec<usize>,
    source: usize,
}
impl Level {
    fn new(start: usize, flags: u8, kind: Wrap, source: usize) -> Self {
        Self {
            start,
            arm: start,
            flags,
            kind,
            prior: None,
            seq: Width::ZERO,
            jumps: vec![],
            source,
        }
    }
    fn width(&self) -> Width {
        let mut w = self.seq;
        if let Some(x) = self.prior {
            w.union(x)
        }
        w
    }
}
// QUO1–16. Escaping punctuation protects it even under x. A leading
// digit must remain separate from a preceding numeric escape.
fn quoted(s: &str) -> Vec<char> {
    if !s.contains("\\Q") {
        return s.chars().collect();
    }
    let mut it = s.chars().peekable();
    let mut v = Vec::new();
    let mut q = false;
    let mut first = false;
    while let Some(c) = it.next() {
        if !q {
            if c == '\\' {
                if let Some(d) = it.next() {
                    if d == 'Q' {
                        q = true;
                        first = true;
                        continue;
                    }
                    v.push(c);
                    v.push(d);
                    continue;
                }
            }
            v.push(c)
        } else if c == '\\' && it.peek() == Some(&'E') {
            it.next();
            q = false
        } else {
            if first && c.is_ascii_digit() {
                v.extend(['\\', 'x', '3'])
            } else if c.is_ascii() && !c.is_ascii_alphanumeric() {
                v.push('\\')
            }
            v.push(c);
            first = false
        }
    }
    v
}
pub fn compile(s: &str) -> Result<Pattern> {
    let chars = quoted(s);
    let out = Pattern {
        masks: vec![],
        code: Vec::with_capacity(chars.len() + 4),
        groups: 0,
        names: Default::default(),
        lists: vec![],
        sets: vec![],
        minimum: 0,
        compact: false,
        straight: None,
        following: 3,
        wide: chars.iter().any(|&x| x as u32 > 65535),
    };
    Reader {
        original: s,
        chars,
        p: 0,
        flags: 0,
        out,
    }
    .read()
}
impl Reader<'_> {
    fn err(&self, desc: impl AsRef<str>, i: usize) -> Failure {
        let mut m = desc.as_ref().to_owned();
        if i != usize::MAX {
            m.push_str(&format!(" near index {i}"))
        }
        m.push('\n');
        m.push_str(self.original);
        if i < self.original.encode_utf16().count() {
            m.push('\n');
            // enum-range-errors. Tabs survive in the caret prefix.
            m.extend(
                self.original
                    .encode_utf16()
                    .take(i)
                    .map(|unit| if unit == 9 { '\t' } else { ' ' }),
            );
            m.push('^')
        }
        Failure {
            class: "java.util.regex.PatternSyntaxException",
            message: m,
        }
    }
    fn raw(&self) -> Option<char> {
        self.chars.get(self.p).copied()
    }
    fn skip(&mut self) {
        if self.flags & X != 0 {
            loop {
                match self.raw() {
                    Some(' ' | '\t'..='\r') => self.p += 1,
                    Some('#') => {
                        while let Some(c) = self.raw() {
                            if c == '\n'
                                || self.flags & D == 0
                                    && matches!(c, '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
                            {
                                break;
                            }
                            self.p += 1
                        }
                    }
                    _ => break,
                }
            }
        }
    }
    fn peek(&mut self) -> Option<char> {
        self.skip();
        self.raw()
    }
    fn take(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.p += 1;
            true
        } else {
            false
        }
    }
    fn read(mut self) -> Result<Pattern> {
        let mut level = Level::new(0, 0, Wrap::Group(0), 0);
        let mut outer = Vec::new();
        let mut literal = false;
        loop {
            let next = self.peek();
            // unfinished-behind. An escape at EOF advances the
            // diagnostic position before the enclosing width check.
            let final_escape =
                next == Some('\\') && !outer.is_empty() && self.p + 1 == self.chars.len();
            let Some(c) = next.filter(|_| !final_escape) else {
                if final_escape {
                    self.p += 2;
                }
                // enum-group-body. Width is checked on the completed
                // body before the parser requires a closing delimiter.
                if matches!(level.kind, Wrap::Probe(Probe::Behind(..))) {
                    let start = level.start;
                    self.patch(&level);
                    if crate::regex::measure::bounds(&self.out.code[start..]).is_none() {
                        return Err(self.err(NO_MAX, self.p - 1));
                    }
                }
                if !outer.is_empty() {
                    return Err(self.err("Unclosed group", self.p));
                }
                // enum-escape. Only a top-level overrun reaches here.
                if self.p > self.chars.len() {
                    return Err(self.err("Unexpected internal error", self.chars.len()));
                }
                self.out.minimum = level.width().min;
                self.patch(&level);
                self.out.plan();
                return Ok(self.out);
            };
            let mut start = self.out.code.len();
            self.p += 1;
            let adjacent = std::mem::take(&mut literal);
            let mut group = None;
            let mut w;
            match c {
                '|' => {
                    level.prior = Some(level.width());
                    level.seq = Width::ZERO;
                    let code = &mut self.out.code;
                    code.insert(level.arm, Op::Branch(start - level.arm + 2));
                    level.jumps.push(code.len());
                    code.push(Op::Skip(0));
                    level.arm = code.len();
                    continue;
                }
                '(' => {
                    let old = self.flags;
                    if let Some(kind) = self.header()? {
                        if outer.len() >= 240 {
                            return Err(Failure::own("group depth exceeds 240"));
                        }
                        outer.push(level);
                        level = Level::new(start, old, kind, self.p)
                    }
                    continue;
                }
                ')' => {
                    let Some(parent) = outer.pop() else {
                        return Err(self.err("Unmatched closing ')'", self.p.wrapping_sub(2)));
                    };
                    start = level.start;
                    w = level.width();
                    self.flags = level.flags;
                    let kind = level.kind;
                    let source = level.source;
                    self.patch(&level);
                    level = parent;
                    match kind {
                        Wrap::Group(n) => group = Some(n),
                        Wrap::Probe(mut probe) => {
                            if let Probe::Behind(neg, ..) = probe {
                                let Some((min, max)) =
                                    crate::regex::measure::bounds(&self.out.code[start..])
                                else {
                                    return Err(self.err(NO_MAX, self.p - 2));
                                };
                                probe = Probe::Behind(
                                    neg,
                                    min,
                                    max,
                                    self.chars[source..].iter().any(|&x| x as u32 > 65535),
                                );
                            }
                            let len = self.out.code.len() - start;
                            self.out.code.insert(start, Op::Check(probe, len + 2));
                            self.out.code.push(Op::Checked);
                            // enum-triples. An atomic region measures its
                            // suffix separately from a loop inside it.
                            if matches!(probe, Probe::Atomic) {
                                w.stop = false;
                            } else {
                                w = Width::ZERO
                            }
                        }
                    }
                }
                '*' | '+' | '?' => {
                    self.skip();
                    return Err(self.err(format!("Dangling meta character '{c}'"), self.p - 1));
                }
                '{' => {
                    self.p -= 1;
                    w = Width::ZERO
                }
                _ => {
                    let op = match c {
                        '[' => self.class()?,
                        '\\' => self.escape(false)?,
                        '.' => Op::One(Test::Dot, self.flags),
                        '^' | '$' => Op::Edge(c, self.flags),
                        _ => Op::One(Test::Literal(c as u32), self.flags),
                    };
                    // answers/literal-advance. Test literals once run
                    // boundaries are known, in plan().
                    if let Op::One(Test::Property(p, neg), _) = op {
                        self.out.wide |= neg || p.wide();
                    }
                    w = Width::atom(op);
                    if matches!(op, Op::Cluster) {
                        w.choice = true;
                        w.min = 1
                    }
                    self.out.code.push(op);
                }
            }
            let repeat = self.quantifier()?;
            // A quantifier or a group delimiter breaks a literal run
            // (answers/unicode versus CAS14).
            if repeat.is_none()
                && !matches!(c, '(' | ')')
                && matches!(self.out.code.get(start), Some(Op::One(Test::Literal(_), _)))
            {
                literal = true;
                if adjacent {
                    for op in &mut self.out.code[start - 1..=start] {
                        if let Op::One(_, f) = op {
                            *f |= RUN;
                        }
                    }
                }
            }
            // GCP26–30 and table. A straight body commits inner captures.
            // Leave its own capture to the repeat, so it can be undone.
            let separate =
                repeat.is_some_and(|r| r.mode != Mode::Keep && !r.optional() && !w.choice);
            if let Some(n) = group.filter(|&n| n > 0 && !separate) {
                // Nested captures around exactly the same region always
                // change together. Store a single reversible span (GRP1).
                let same = matches!(self.out.code.get(start), Some(Op::Open));
                if let Some(Op::Close(first, _)) = self
                    .out
                    .code
                    .last_mut()
                    .filter(|x| same && matches!(x,Op::Close(k,_) if *k==n+1))
                {
                    *first = n;
                } else {
                    self.out.code.insert(start, Op::Open);
                    self.out.code.push(Op::Close(n, n + 1))
                }
            }
            if let Some(mut r) = repeat {
                r.commit = r.mode == Mode::Keep || separate || group.is_none();
                if separate {
                    r.capture = group.unwrap_or(0)
                }
                let len = self.out.code.len() - start;
                r.group = group.is_some();
                // width-products. Only an open greedy run leaves
                // the last independent end unchanged. An explicit
                // upper bound of 2147483647 is still a counted loop.
                r.scalar = !r.explicit_limit
                    && group.is_none()
                    && len == 1
                    && matches!(self.out.code[start], Op::One(..))
                    && r.mode == Mode::Greedy
                    && r.max == MAX;
                self.out.code.insert(start, Op::Loop(r, len + 2));
                self.out.code.push(Op::Again(len + 1));
                // clusters-tails and f-cluster-loop. A choice loop stops
                // counting inside this body. An optional or committed
                // wrapper still counts the suffix outside the body.
                w.stop = !r.commit && !r.optional();
                w.min = if !r.commit {
                    0
                } else {
                    w.min.saturating_mul(r.min)
                };
                w.choice |= r.min != r.max;
            }
            level.seq.append(w);
        }
    }
    fn patch(&mut self, level: &Level) {
        let code = &mut self.out.code;
        for &j in &level.jumps {
            code[j] = Op::Skip(code.len() - j)
        }
    }
}
