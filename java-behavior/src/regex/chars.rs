// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

use crate::regex::{program::*, unicode::*, Pattern};
pub fn line(x: u32, f: u8) -> bool {
    x == 10 || f & D == 0 && matches!(x, 13 | 133 | 0x2028 | 0x2029)
}
pub fn fold(x: u32, f: u8) -> u32 {
    if f & U != 0 {
        lower(upper(x))
    } else if (65..=90).contains(&x) {
        x + 32
    } else {
        x
    }
}
pub fn folded_letter(x: u32, f: u8) -> bool {
    f & (I | U) == (I | U) && upper(x) != fold(x, f)
}
// CAS14/15. An uncased literal is exact, even if another character maps to it.
fn literal(y: u32, x: u32, f: u8) -> bool {
    x == y
        || f & I != 0
            && (f & U == 0 || f & RUN != 0 || upper(y) != lower(upper(y)))
            && fold(y, f) == fold(x, f)
}
fn range(a: u32, b: u32, x: u32, f: u8) -> bool {
    let hit = |c| (a..=b).contains(&c);
    hit(x)
        || f & I != 0
            && if f & U != 0 {
                hit(upper(x)) || hit(fold(x, f))
            } else {
                x < 128 && (hit(fold(x, f)) || hit(upper(x)))
            }
}
impl Pattern {
    pub(crate) fn accepts(&self, t: Test, x: u32, f: u8) -> bool {
        match t {
            Test::Literal(y) => literal(y, x, f),
            Test::Dot => f & S != 0 || !line(x, f),
            Test::Property(p, n) => p.has(x) != n,
            Test::Class(k) => self.member(k, x, f) == Some(true),
        }
    }
    // answers/ampersands, round 2 broken. A missing predicate can throw
    // only when its left operand passes. Propagate that result through
    // unions and intersections in left-to-right evaluation order.
    pub(crate) fn member(&self, k: usize, x: u32, f: u8) -> Option<bool> {
        let mut v = [Some(false); CLASS_SLOTS];
        let mut n = 0;
        for m in &self.sets[k] {
            v[n] = match *m {
                Member::List(i) => {
                    Some(x < 256 && self.lists[i][x as usize / 128] & (1 << (x % 128)) != 0)
                }
                Member::Literal(y) => Some(literal(y, x, f)),
                Member::Range(a, b) => Some(range(a, b, x, f)),
                Member::Property(p) => Some(p.has(x)),
                Member::Missing | Member::Not => {
                    let a = v[n - 1];
                    v[n - 1] = if matches!(m, Member::Missing) {
                        a.filter(|&b| !b)
                    } else {
                        a.map(|b| !b)
                    };
                    continue;
                }
                Member::Last => {
                    n -= 1;
                    v[n - 1] = v[n - 1].and(v[n]);
                    continue;
                }
                Member::Or | Member::And => {
                    n -= 1;
                    if v[n - 1] == Some(matches!(m, Member::And)) {
                        v[n - 1] = v[n];
                    }
                    continue;
                }
            };
            n += 1
        }
        v[0]
    }
}

// Cache membership of the ASCII subset. Build ranges with two shifts,
// keeping the common compile path independent of the length of a range.
fn interval(low: u32, high: u32) -> u128 {
    if low > 127 {
        return 0;
    }
    (u128::MAX << low) & (u128::MAX >> (127 - high.min(127)))
}
fn enumerate(test: impl Fn(u32) -> bool) -> u128 {
    let mut m = 0;
    for x in 0..128 {
        if test(x) {
            m |= 1 << x
        }
    }
    m
}
fn letters(a: u32, b: u32, f: u8) -> u128 {
    let m = interval(a, b);
    if f & I == 0 {
        return m;
    }
    if f & U != 0 {
        return enumerate(|x| range(a, b, x, f));
    }
    m | ((m & interval(65, 90)) << 32) | ((m & interval(97, 122)) >> 32)
}
fn property(p: crate::regex::property::Property) -> u128 {
    use crate::regex::property::Property::*;
    match p {
        Ascii("Digit") | Types(512) => interval(48, 57),
        Ascii("Word") | Word => interval(48, 57) | interval(65, 90) | interval(97, 122) | 1 << 95,
        Ascii("Space") | Space => interval(9, 13) | 1 << 32,
        _ => enumerate(|x| p.has(x)),
    }
}
impl Pattern {
    pub(crate) fn mask(&self, t: Test, f: u8) -> u128 {
        match t {
            Test::Literal(c) if c >= 128 && f & I != 0 => enumerate(|x| literal(c, x, f)),
            Test::Literal(c) => letters(c, c, f),
            Test::Dot if f & S != 0 => u128::MAX,
            Test::Dot => !(1 << 10 | if f & D == 0 { 1 << 13 } else { 0 }),
            Test::Property(p, neg) => property(p) ^ if neg { u128::MAX } else { 0 },
            Test::Class(k) => {
                let mut v = Vec::with_capacity(4);
                for &m in &self.sets[k] {
                    let val = match m {
                        Member::List(i) => self.lists[i][0],
                        Member::Literal(x) => self.mask(Test::Literal(x), f),
                        Member::Range(a, b) => letters(a, b, f),
                        Member::Property(p) => property(p),
                        Member::Missing => 0, // Fallible classes never use masks.
                        Member::Not => !v.pop().unwrap_or(0u128),
                        Member::Last => {
                            let last = v.pop().unwrap_or(0);
                            v.pop();
                            last
                        }
                        Member::Or => v.pop().unwrap_or(0) | v.pop().unwrap_or(0),
                        Member::And => v.pop().unwrap_or(0) & v.pop().unwrap_or(0),
                    };
                    v.push(val)
                }
                v.first().copied().unwrap_or(0)
            }
        }
    }
}
