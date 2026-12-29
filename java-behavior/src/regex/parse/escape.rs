// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

use super::*;
use crate::regex::property::{resolve, Property};
impl Reader<'_> {
    // ESC, PRN and edges. Preserve interior blanks in names.
    fn braced(&mut self, property: bool) -> Result<String> {
        if !self.take('{') {
            if !property {
                return Err(self.err("Illegal character name escape sequence", self.p));
            }
            let ch = self.raw().unwrap_or('\0');
            self.p += 1;
            return Ok(ch.to_string());
        }
        // unicode-names. Character names retain leading text that
        // property scanning would skip in comment mode.
        if property {
            self.skip();
        }
        let start = self.p;
        let mut before_skip = self.p;
        while let Some(c) = self.peek() {
            if c == '}' {
                if property && self.p == start {
                    return Err(self.err("Empty character family", self.p));
                }
                self.p += 1;
                return Ok(self.chars[start..self.p - 1].iter().collect());
            }
            self.p += 1;
            before_skip = self.p
        }
        Err(self.err(
            if property {
                "Unclosed character family"
            } else {
                "Unclosed character name escape sequence"
            },
            if property || self.p == start || before_skip < self.p {
                self.p
            } else {
                self.p - 1
            },
        ))
    }
    fn hex(&mut self, n: usize) -> Result<u32> {
        let mut x = 0;
        for _ in 0..n {
            let Some(d) = self.peek().and_then(|c| c.to_digit(16)) else {
                return Err(self.err(
                    if n == 4 {
                        "Illegal Unicode escape sequence"
                    } else {
                        "Illegal hexadecimal escape sequence"
                    },
                    self.p,
                ));
            };
            x = x * 16 + d;
            self.p += 1
        }
        Ok(x)
    }
    fn scalar(&mut self) -> Result<u32> {
        let x = self.hex(4)?;
        if (0xd800..=0xdbff).contains(&x) {
            let p = self.p;
            if self.take('\\') && self.take('u') {
                let y = self.hex(4)?;
                if (0xdc00..=0xdfff).contains(&y) {
                    return Ok(65536 + (x - 0xd800) * 1024 + y - 0xdc00);
                }
            }
            self.p = p
        }
        Ok(x)
    }
    pub(super) fn escape(&mut self, in_class: bool) -> Result<Op> {
        let f = self.flags;
        let Some(c) = self.raw() else {
            // Round 2 broken. The enclosing delimiter takes precedence.
            if in_class {
                return Err(self.err("Unclosed character class", self.p));
            }
            return Err(self.err("Unexpected internal error", self.p));
        };
        self.p += 1;
        let x = match c {
            'n' => 10,
            'r' => 13,
            'a' => 7,
            'f' => 12,
            't' => 9,
            'e' => 27,
            'c' => {
                if self.raw().is_none() {
                    return Err(self.err("Illegal control escape sequence", self.p - 1));
                }
                // control-comments and width-error-order. Skipping
                // through EOF consumes a zero operand. The enclosing
                // class or group can then diagnose its own error first.
                let x = self.peek().unwrap_or('\0');
                self.p += 1;
                x as u32 ^ 64
            }
            '0' => {
                let Some(mut n) = self.peek().and_then(|c| c.to_digit(8)) else {
                    return Err(self.err("Illegal octal escape sequence", self.p));
                };
                self.p += 1;
                for _ in 0..if n < 4 { 2 } else { 1 } {
                    if let Some(d) = self.peek().and_then(|c| c.to_digit(8)) {
                        n = n * 8 + d;
                        self.p += 1
                    } else {
                        break;
                    }
                }
                n
            }
            'u' => self.scalar()?,
            'x' if self.take('{') => {
                self.skip();
                let start = self.p;
                let mut n = 0;
                while let Some(d) = self.peek().and_then(|c| c.to_digit(16)) {
                    n = n * 16 + d;
                    if n > 0x10ffff {
                        return Err(self.err("Hexadecimal codepoint is too big", self.p));
                    }
                    self.p += 1
                }
                if self.p == start {
                    return Err(self.err("Illegal hexadecimal escape sequence", start - 1));
                }
                if !self.take('}') {
                    return Err(self.err("Unclosed hexadecimal escape sequence", self.p));
                }
                n
            }
            'x' => self.hex(2)?,
            'N' => {
                let name = self.braced(false)?;
                crate::regex::unicode::named(&name).ok_or_else(|| {
                    self.err(format!("Unknown character name [{name}]"), self.p - 1)
                })?
            }
            'p' | 'P' => {
                let name = self.braced(true)?;
                let prop = resolve(&name, f & I != 0, f & CLASS != 0)
                    .map_err(|d| self.err(d, self.p - 1))?;
                return Ok(Op::One(Test::Property(prop, c == 'P'), f));
            }
            'd' | 'D' | 's' | 'S' | 'w' | 'W' | 'h' | 'H' | 'v' | 'V' => {
                let a = f & CLASS == 0;
                let prop = match c.to_ascii_lowercase() {
                    'd' if a => Property::Ascii("Digit"),
                    'd' => Property::Types(512),
                    's' if a => Property::Ascii("Space"),
                    's' => Property::Space,
                    'w' if a => Property::Ascii("Word"),
                    'w' => Property::Word,
                    'v' => Property::Vertical,
                    _ => Property::Horizontal,
                };
                return Ok(Op::One(Test::Property(prop, c.is_ascii_uppercase()), f));
            }
            '1'..='9' if !in_class => {
                let mut n = c as usize - 48;
                while let Some(x) = self.peek().and_then(|d| d.to_digit(10)) {
                    let next = n.saturating_mul(10).saturating_add(x as usize);
                    if next > self.out.groups {
                        break;
                    }
                    n = next;
                    self.p += 1
                }
                return Ok(Op::Ref(n, f));
            }
            'k' if !in_class => {
                if !self.take('<') {
                    return Err(self.err(
                        "\\k is not followed by '<' for named capturing group",
                        self.p,
                    ));
                }
                let s = self.name()?;
                let &n = self.out.names.get(&s).ok_or_else(|| {
                    self.err(
                        format!("named capturing group <{s}> does not exist"),
                        self.p - 1,
                    )
                })?;
                return Ok(Op::Ref(n, f));
            }
            'R' if !in_class => return Ok(Op::Line),
            'X' if !in_class => return Ok(Op::Cluster),
            'A' | 'z' | 'Z' | 'G' | 'b' | 'B' if !in_class => {
                if c == 'b' && self.peek() == Some('{') && self.chars.get(self.p + 1) == Some(&'g')
                {
                    self.p += 2;
                    if !self.take('}') {
                        return Err(self.err("Illegal/unsupported escape sequence", self.p));
                    }
                    return Ok(Op::Edge('g', f));
                }
                return Ok(Op::Edge(c, f));
            }
            _ if c.is_ascii_alphanumeric() => {
                return Err(self.err("Illegal/unsupported escape sequence", self.p - 1))
            }
            _ => c as u32,
        };
        Ok(Op::One(Test::Literal(x), f))
    }
}
