// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// Character public data and Unicode 13. Each directory entry selects 128 values.
fn offset(b: &[u8], x: u32, width: usize) -> usize {
    let i = x as usize;
    let p = i / 128 * 2;
    let page = u16::from_le_bytes([b[p], b[p + 1]]) as usize;
    17408 + (page * 128 + i % 128) * width
}
pub fn facts(x: u32) -> u64 {
    if x > 0x10ffff {
        return 0;
    }
    let b = include_bytes!("data/facts");
    let p = offset(b, x, 8);
    u64::from_le_bytes(std::array::from_fn(|i| b[p + i]))
}
fn int(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]])
}
fn map(b: &[u8], x: u32) -> u32 {
    if x > 0x10ffff {
        return x;
    }
    x.wrapping_add(int(b, offset(b, x, 4)))
}
pub fn upper(x: u32) -> u32 {
    map(include_bytes!("data/upper"), x)
}
pub fn lower(x: u32) -> u32 {
    map(include_bytes!("data/lower"), x)
}
// Unicode 13 SpecialCasing, answers/key-context. The two relevant
// full lowercase exceptions are dotted I and contextual capital sigma.
pub fn lowercase_key(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    let mut key = String::new();
    for (i, c) in s.char_indices() {
        match c {
            'İ' => key.push_str("i\u{307}"),
            'Σ' if cased(s[..i].char_indices().rev(), true)
                && !cased(s[i + c.len_utf8()..].char_indices(), false) =>
            {
                key.push('ς')
            }
            _ => key.push(char::from_u32(lower(c as u32)).unwrap_or(c)),
        }
    }
    key
}
// sigma-all. A word can contain both letters and numbers. Combining
// marks attach to the preceding base, even when scanning backwards.
#[derive(Clone, Copy, PartialEq)]
enum Base {
    Letter,
    Number,
}

fn cased(chars: impl Iterator<Item = (usize, char)>, backward: bool) -> bool {
    use Base::*;
    let mut previous = Letter;
    let mut required = None;
    let mut mark = false;
    let mut cased_mark = false;
    for (index, c) in chars {
        let x = c as u32;
        let cat = facts(x) & 31;
        if c.len_utf16() == 2 && (backward && index > 0 || !matches!(cat, 1..=3)) {
            return false;
        }
        // sigma-all, AcS and AScA. These intervals split otherwise
        // continuous letters, including iteration and length marks.
        if matches!(x, 0x3005 | 0x3041..=0x3094 | 0x309d..=0x309e |
            0x30a1..=0x30fa | 0x30fc..=0x30fe | 0x4e00..=0x9fa5 | 0xf900..=0xfa2d)
        {
            return false;
        }
        let base = match cat {
            1..=5 | 8 => Letter,
            9..=11 => Number,
            16 if c != '\u{ad}' => continue,
            6 | 7 => {
                if backward {
                    mark = true;
                    cased_mark |= c == '\u{345}';
                } else if required.is_some() {
                    return false;
                } else if c == '\u{345}' {
                    return true;
                }
                continue;
            }
            _ => {
                if required.is_some() || mark {
                    return false;
                }
                // sigma-all, A1c1S and AS1c1A against AcS and AScA.
                // Danda links a letter on the left to a number on the
                // right (Ac1S, ASc1A against A1cS and AS1cA).
                required = Some(match c {
                    '"' | '\'' | '.' => previous,
                    ',' | '\u{66b}' if previous == Number => Number,
                    '\u{964}' | '\u{965}' if backward && previous == Number => Letter,
                    '\u{964}' | '\u{965}' if !backward && previous == Letter => Number,
                    _ if previous == Letter
                        && (matches!(cat, 20 | 23) || matches!(c, '\u{ad}' | '\u{2027}')) =>
                    {
                        Letter
                    }
                    _ => return false,
                });
                continue;
            }
        };
        if required.take().is_some_and(|kind| kind != base) {
            return false;
        }
        // cS and ASc distinguish the cased subset of modifier letters
        // and letter numbers from the Character case properties.
        if cased_mark
            || matches!(cat, 1..=3)
            || matches!(x,
            0x02b0..=0x02b8 | 0x02c0..=0x02c1 | 0x02e0..=0x02e4 |
            0x037a | 0x1d2c..=0x1d61 | 0x2160..=0x217f)
        {
            return true;
        }
        previous = base;
        mark = false;
    }
    false
}
pub fn cluster(x: u32) -> u8 {
    let b = include_bytes!("data/clusters");
    if x > 0x10ffff {
        return 0;
    }
    if (0xd800..=0xdfff).contains(&x) {
        return 3;
    }
    b[offset(b, x, 1)]
}
// ESC12–14 and Character.codePointOf
pub fn named(s: &str) -> Option<u32> {
    let s = s.trim_matches(|c| c <= ' ').to_uppercase();
    if let Some((name, num)) = s.rsplit_once(' ') {
        if let Ok(c) = u32::from_str_radix(num, 16) {
            if num == format!("{c:X}") {
                for row in include_str!("data/series.txt").lines() {
                    let mut f = row.split('\t');
                    if f.next()? == name {
                        let lo = f.next()?.parse::<u32>().ok()?;
                        let hi = f.next()?.parse::<u32>().ok()?;
                        if (lo..=hi).contains(&c) {
                            return Some(c);
                        }
                    }
                }
            }
        }
    }
    let b = include_bytes!("data/names");
    let mut lo = 0;
    let mut hi: usize = include_str!("data/count").parse().ok()?;
    let base = 8 * hi + 4;
    while lo < hi {
        let m = (lo + hi) / 2;
        let key = &b[base + int(b, m * 8) as usize..base + int(b, m * 8 + 8) as usize];
        match key.cmp(s.as_bytes()) {
            std::cmp::Ordering::Less => lo = m + 1,
            std::cmp::Ordering::Greater => hi = m,
            _ => return Some(int(b, m * 8 + 4)),
        }
    }
    None
}
