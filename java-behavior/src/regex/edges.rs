// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// LIN, GRB. Work from the left and right characters at a position.
use crate::regex::{chars::line, input::Input, program::*, property::word, unicode::*, Failure};
impl Input<'_> {
    fn is_word(&mut self, p: usize, f: u8) -> bool {
        if p >= self.len {
            return false;
        }
        let x = self.at(p);
        if f & CLASS != 0 {
            return word(x);
        }
        if x == 95 {
            return true;
        }
        // Reuse the base when walking a long run of marks (LIN34).
        let mut i = p;
        let base = loop {
            if i == self.base_cache.0 {
                break self.base_cache.1;
            }
            match facts(self.at(i)) & 31 {
                1..=5 | 9 => break true,
                // answers/unicode. A base search walks by units. A low
                // surrogate immediately before a mark is not a letter.
                6 if i > 0 => i -= 1,
                _ => break false,
            }
        };
        self.base_cache = (p, base);
        base
    }
    pub fn edge(
        &mut self,
        c: char,
        f: u8,
        p: usize,
        g: usize,
        last: usize,
    ) -> Result<bool, Failure> {
        let end = p == self.len;
        let here = self.unit(p);
        let prev = self.unit(p.wrapping_sub(1));
        let between = f & D == 0 && prev == 13 && here == 10;
        Ok(match c {
            'A' => p == 0,
            'z' => end,
            'G' => p == g,
            '^' => {
                if f & M == 0 {
                    p == 0
                } else {
                    !end && (p == 0 || line(prev, f) && !between)
                }
            }
            '$' | 'Z' => {
                end || !between
                    && line(here, f)
                    && (c == '$' && f & M != 0
                        || p + 1 == self.len
                        || here == 13 && self.unit(p + 1) == 10 && p + 2 == self.len)
            }
            'b' | 'B' => {
                // Inside a pair both adjacent units are isolated.
                let left = p > 0 && !between_pair(here, prev) && self.is_word(self.prev(p), f);
                (left != self.is_word(p, f)) == (c == 'b')
            }
            _ if p == 0 || end => true,
            _ if between_pair(here, prev) => false,
            _ if last >= self.len => return Err(self.bounds()),
            _ => self.cluster_end(last) <= p,
        })
    }
    // Unicode 13 UAX 29, rules GB3–GB13.
    pub fn cluster_end(&mut self, start: usize) -> usize {
        if self.cluster_cache.0 == start {
            return self.cluster_cache.1;
        }
        let mut a = cluster(self.at(start));
        let mut i = self.next(start);
        let mut odd = a == 6;
        let emoji = a == 14;
        while i < self.len {
            let b = cluster(self.at(i));
            let join = match (a, b) {
                (1, 2) => true,
                (1..=3, _) | (_, 1..=3) => false,
                (9, 9 | 10 | 12 | 13)
                | (10 | 12, 10 | 11)
                | (11 | 13, 11)
                | (_, 4 | 5 | 8)
                | (7, _) => true,
                (5, 14) => emoji,
                (6, 6) => odd,
                _ => false,
            };
            if !join {
                break;
            }
            if b == 6 {
                odd = !odd
            }

            a = b;
            i = self.next(i)
        }
        self.cluster_cache = (start, i);
        i
    }
}

fn between_pair(x: u32, y: u32) -> bool {
    (0xdc00..=0xdfff).contains(&x) && (0xd800..=0xdbff).contains(&y)
}
