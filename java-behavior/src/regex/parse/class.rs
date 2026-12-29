// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

use super::*;
use Member::*;
// CLS, AMP, more. Emit postfix set operations, reducing unions eagerly.
impl Reader<'_> {
    pub(super) fn class(&mut self) -> Result<Op> {
        let mut members = vec![];
        self.members(&mut members, 0, true)?;
        // Validate the operand count before using the fixed evaluation stack.
        let mut slots = 0;
        for item in &members {
            match item {
                And | Or | Last if slots >= 2 => slots -= 1,
                Not | Missing if slots >= 1 => (),
                List(_) | Literal(_) | Range(..) | Property(_) if slots < CLASS_SLOTS - 1 => {
                    slots += 1
                }
                _ => return Err(Failure::own("incomplete && expression")),
            }
        }
        if slots != 1 {
            return Err(Failure::own("incomplete && expression"));
        }
        // answers/literal-advance. Distinguish a folded range or
        // separate cased letter from the shared Latin-1 list.
        self.out.wide |= members.iter().any(|m| match *m {
            // complement-spacing. A missing intersection predicate
            // also makes the enclosing search advance by pairs.
            Not | Missing => true,
            Property(p) => p.wide(),
            // set-advance. Ranges crossing surrogate values and
            // ASCII-insensitive ranges also use pair steps.
            Range(x, y) => y > 65535 || (x <= 0xdfff && y >= 0xd800) || self.flags & I != 0,
            Literal(x) => {
                matches!(x, 0xd800..=0xdfff | 0x10000..)
                    || crate::regex::chars::folded_letter(x, self.flags)
            }
            _ => false,
        });
        let n = self.out.sets.len();
        let fallible = members.iter().any(|m| matches!(m, Missing));
        self.out.sets.push(members);
        Ok(if fallible {
            Op::FallibleClass(n, self.flags)
        } else {
            Op::One(Test::Class(n), self.flags)
        })
    }
    fn element(&mut self) -> Result<Test> {
        let Some(c) = self.raw() else {
            return Err(self.err("Illegal character range", self.p));
        };
        self.p += 1;
        if c == '\\' {
            if let Op::One(t, _) = self.escape(true)? {
                return Ok(t);
            }
            return Err(self.err("Illegal/unsupported escape sequence", self.p - 1));
        }
        Ok(Test::Literal(c as u32))
    }
    fn item(&mut self, v: &mut Vec<Member>) -> Result<()> {
        let mut t = self.element()?;
        if matches!(
            t,
            Test::Property(crate::regex::property::Property::Vertical, false)
        ) && self.raw() == Some('-')
        {
            t = Test::Literal(11)
        }
        match t {
            Test::Literal(x) => {
                if self.peek() == Some('-')
                    && !matches!(self.chars.get(self.p + 1), Some(']' | '['))
                {
                    self.p += 1;
                    self.skip();
                    if self.raw() == Some('\\')
                        && matches!(self.chars.get(self.p + 1), Some('p' | 'P'))
                    {
                        return Err(self.err("Illegal/unsupported escape sequence", self.p + 1));
                    }
                    // diagnostic-end and header-range. Compare a final
                    // escape as zero before checking the missing close.
                    if x != 0 && self.raw() == Some('\\') && self.p + 1 == self.chars.len() {
                        return Err(self.err("Illegal character range", self.p + 1));
                    }
                    // enum-escape, class-quoted. Missing compares as
                    // zero too. A raw upper endpoint skips x-mode blanks.
                    if x == 0 && self.raw().is_none() {
                        return Err(self.err("Unclosed character class", self.p));
                    }
                    let raw = self.raw() != Some('\\');
                    let y = match self.element()? {
                        Test::Literal(y) => y,
                        Test::Property(crate::regex::property::Property::Vertical, false) => 11,
                        _ => return Err(self.err("Illegal character range", self.p - 1)),
                    };
                    if raw {
                        self.skip();
                    }
                    if y < x {
                        return Err(self.err("Illegal character range", self.p - 1));
                    }
                    v.push(Range(x, y))
                } else {
                    v.push(Literal(x))
                }
            }
            Test::Property(p, n) => {
                v.push(Property(p));
                if n {
                    v.push(Not)
                }
            }
            _ => return Err(self.err("Bad class syntax", self.p - 1)),
        }
        Ok(())
    }

    // AMP9-15 and more. A nested right operand includes the following
    // nested sets and any remaining flat expression, in union.
    fn right(&mut self, v: &mut Vec<Member>, depth: usize) -> Result<()> {
        let start = v.len();
        while self.take('[') {
            let join = v.len() != start;
            self.members(v, depth + 1, true)?;
            if join {
                v.push(Or)
            }
        }
        if !matches!(self.peek(), Some(']' | '&') | None) {
            self.members(v, depth + 1, false)?;
            v.push(Or)
        }
        Ok(())
    }

    fn members(&mut self, v: &mut Vec<Member>, depth: usize, bracket: bool) -> Result<()> {
        if depth > CLASS_DEPTH {
            return Err(Failure::own("class depth exceeds 220"));
        }
        // b-comments2. A space before ^ makes it a member even under x.
        let negate = bracket && self.raw() == Some('^');
        self.p += usize::from(negate);
        let mut terms = Union::new(v.len());
        // A flat right operand extends to the end of the class. Reduce
        // preceding intersections as we go, independent of chain length.
        let mut prior = false;
        loop {
            let Some(c) = self.peek() else {
                return Err(self.err("Unclosed character class", self.p - 1));
            };
            let active = v.len() > terms.start || terms.pending;
            if c == ']' && active {
                if bracket {
                    self.p += 1
                }
                break;
            }
            if c == '&' {
                self.p += 1;
                if self.take('&') {
                    match self.peek() {
                        Some(']' | '&') => {
                            if !active {
                                return Err(self.err("Bad class syntax", self.p - 1));
                            }
                            terms.incomplete(v);
                        }
                        Some('[') => {
                            terms.finish(v);
                            self.right(v, depth)?;
                            if active {
                                v.push(And)
                            }
                            terms.joined();
                        }
                        _ => {
                            terms.finish(v);
                            if prior {
                                v.push(And)
                            }
                            prior |= active;
                            terms = Union::new(v.len());
                        }
                    }
                    continue;
                }
                self.p -= 1;
                self.skip();
            }
            let from = v.len();
            if c == '[' {
                self.p += 1;
                self.members(v, depth + 1, true)?;
            } else {
                self.item(v)?;
            }
            // A bracketed singleton belongs to its own list.
            match v[from..] {
                [Literal(x)] if c != '[' && direct(x, self.flags) => {
                    let id = *terms.list.get_or_insert_with(|| {
                        self.out.lists.push([0; 2]);
                        self.out.lists.len() - 1
                    });
                    add(&mut self.out.lists[id], x, self.flags);
                    v.pop();
                    terms.pending = true;
                    terms.last_set = None;
                    continue;
                }
                _ => terms.last_set = Some(from),
            }
            if from > terms.start {
                v.push(Or)
            }
        }
        terms.finish(v);
        if prior {
            v.push(And)
        }
        if negate {
            v.push(Not)
        }
        Ok(())
    }
}

// answers/class-lists. Direct letters must have the entire simple
// fold class in Latin-1. These are the exceptions from Character case
// data, verified exhaustively in the test below.
fn direct(x: u32, flags: u8) -> bool {
    x < 256
        && (flags & (I | U) != (I | U)
            || !matches!(x, 73 | 75 | 83 | 105 | 107 | 115 | 181 | 197 | 229 | 255))
}
fn add(list: &mut [u128; 2], x: u32, flags: u8) {
    let mut set = |n: u32| list[n as usize / 128] |= 1 << (n % 128);
    set(x);
    if flags & I != 0 && (flags & U != 0 || x < 128) {
        set(crate::regex::unicode::upper(x));
        set(crate::regex::unicode::lower(x));
    }
}

// answers/intersection-tail and class-lists. All occurrences of the
// direct list in a union see later additions, even across a nested set.
// A single & can resume the list after an intersection.
struct Union {
    start: usize,
    list: Option<usize>,
    pending: bool,
    last_set: Option<usize>,
}
impl Union {
    fn new(start: usize) -> Self {
        Self {
            start,
            list: None,
            pending: false,
            last_set: None,
        }
    }
    fn joined(&mut self) {
        self.last_set = Some(self.start);
    }
    fn incomplete(&mut self, v: &mut Vec<Member>) {
        if let Some(first) = self.last_set {
            self.pending = false;
            // nested-errors and b-class-and-single. The earlier
            // union can still throw before testing the last set.
            if first > self.start {
                if let Some(op @ Or) = v.last_mut() {
                    *op = Last;
                }
            }
        } else {
            let mixed = v.len() > self.start;
            self.finish(v);
            if mixed {
                v.push(Missing);
            }
        }
        // enum-class-and. The result now counts as a separate set
        // even when the left operand was only a direct list.
        self.joined();
    }
    fn finish(&mut self, v: &mut Vec<Member>) {
        // enum-class-list. Test nested predicates before this list,
        // including when a successful literal came first in the text.
        if self.pending {
            if let Some(id) = self.list {
                let any = v.len() > self.start;
                v.push(List(id));
                if any {
                    v.push(Or);
                }
            }
            self.pending = false;
        }
    }
}

#[test]
fn direct_fold_classes() {
    use crate::regex::chars::{fold, folded_letter};
    let mut outside = [false; 256];
    for x in 256..=0x10ffff {
        if let Some(hit) = outside.get_mut(fold(x, I | U) as usize) {
            *hit = true;
        }
    }
    for x in 0..256 {
        let y = fold(x, I | U);
        if direct(x, I | U) {
            let mut list = [0; 2];
            add(&mut list, x, I | U);
            for z in 0..256 {
                let found = list[z as usize / 128] & (1 << (z % 128)) != 0;
                assert_eq!(
                    found,
                    x == z || folded_letter(x, I | U) && y == fold(z, I | U)
                );
            }
        }
        let external = y >= 256 || outside[y as usize];
        assert_eq!(
            direct(x, I | U),
            !folded_letter(x, I | U) || !external,
            "{x}"
        );
    }
}
