// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// Index by UTF-16 units even when a search restarts inside a pair (FND3).
use crate::regex::Failure;
pub struct Input<'a> {
    pub text: &'a str,
    wide: Vec<u16>,
    pub len: usize,
    pub cluster_cache: (usize, usize),
    pub base_cache: (usize, bool),
}
impl<'a> Input<'a> {
    pub fn new(s: &'a str) -> Self {
        let wide = if s.is_ascii() {
            vec![]
        } else {
            s.encode_utf16().collect()
        };
        let len = if wide.is_empty() { s.len() } else { wide.len() };
        Self {
            text: s,
            wide,
            len,
            cluster_cache: (usize::MAX, 0),
            base_cache: (usize::MAX, false),
        }
    }
    pub fn unit(&self, p: usize) -> u32 {
        if self.wide.is_empty() {
            self.text.as_bytes().get(p).map_or(u32::MAX, |&x| x as u32)
        } else {
            self.wide.get(p).map_or(u32::MAX, |&x| x as u32)
        }
    }
    pub fn at(&self, p: usize) -> u32 {
        let c = self.unit(p);
        if (0xd800..=0xdbff).contains(&c) {
            let d = self.unit(p + 1);
            if (0xdc00..=0xdfff).contains(&d) {
                return 65536 + (c - 0xd800) * 1024 + d - 0xdc00;
            }
        }
        c
    }
    pub fn next(&self, p: usize) -> usize {
        p + 1 + usize::from(self.at(p) > 65535)
    }
    pub fn prev(&self, p: usize) -> usize {
        if p >= 2 && self.at(p - 2) > 65535 {
            p - 2
        } else {
            p.saturating_sub(1)
        }
    }
    // LBX, enum-group-body and pairs-in-group. Return the nearest
    // and farthest candidate. A scalar walk clamps even the minimum
    // at the start. Unit distances instead use signed subtraction.
    pub fn behind(&self, pos: usize, min: usize, max: usize, wide: bool) -> Option<(usize, usize)> {
        if !wide {
            let nearest = pos.checked_sub(min)?;
            let distance = (pos as i32).wrapping_sub(max as i32);
            return (distance <= nearest as i32).then_some((nearest, pos.saturating_sub(max)));
        }
        let nearest = self.retreat(pos, min);
        let limit = max as i32;
        let farthest = if limit >= 0 {
            // cluster-width. Both distances clamp separately, so
            // even inverted counts may designate the same start.
            self.retreat(pos, max)
        } else {
            // A negative maximum measures the distance forward. Signed
            // negation of the most negative value gives no steps.
            let steps = limit.wrapping_neg().max(0) as usize;
            let mut end = pos;
            if steps >= self.len - pos {
                end = self.len;
            } else {
                for _ in 0..steps {
                    if end == self.len {
                        break;
                    }
                    end = self.next(end);
                }
            }
            pos.saturating_sub(end - pos)
        };
        (nearest >= farthest).then_some((nearest, farthest))
    }
    fn retreat(&self, mut p: usize, steps: usize) -> usize {
        if steps >= p {
            return 0;
        }
        if self.wide.is_empty() {
            return p - steps;
        }
        for _ in 0..steps {
            if p == 0 {
                break;
            }
            p = self.prev(p);
        }
        p
    }
    pub fn slice(&self, a: usize, b: usize) -> Result<&'a str, Failure> {
        if self.wide.is_empty() {
            return self
                .text
                .get(a..b)
                .ok_or_else(|| Failure::own("invalid match span"));
        }
        let mut n = 0;
        let mut start = None;
        for (i, c) in self
            .text
            .char_indices()
            .chain(std::iter::once((self.text.len(), '\0')))
        {
            if n == a {
                start = Some(i)
            }
            if n == b {
                if let Some(x) = start {
                    return Ok(&self.text[x..i]);
                }
                break;
            }
            n += c.len_utf16()
        }
        Err(Failure::own("a returned span divides a surrogate pair"))
    }
    pub fn bounds(&self) -> Failure {
        let n = self.len;
        Failure {
            class: "java.lang.StringIndexOutOfBoundsException",
            message: if self.text.chars().any(|x| x as u32 > 255) {
                format!("index {n}, length {n}")
            } else {
                format!("String index out of range: {n}")
            },
        }
    }
}

#[cfg(test)]
impl Input<'_> {
    pub fn storage(&self) -> usize {
        self.wide.capacity() * std::mem::size_of::<u16>()
    }
}
