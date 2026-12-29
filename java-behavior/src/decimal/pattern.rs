// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

//! Rule C8: the pattern language of the Javadoc of `DecimalFormat`, without exponents and currency signs.

use super::decimal_format::{DecimalFormat, IllegalArgument};

pub(crate) struct Parts {
    pub prefix: String,
    pub suffix: String,
    pub negative_prefix: String,
    pub negative_suffix: String,
    pub multiplier: u32,
    pub min_whole: u32,
    pub min_fraction: u32,
    pub max_fraction: u32,
    pub group: u32,
    pub always_point: bool,
}

fn unsupported(what: &str, pattern: &str) -> IllegalArgument {
    IllegalArgument { message: format!("{what} not supported in pattern \"{pattern}\""), unsupported: true }
}

fn illegal(message: String) -> IllegalArgument {
    IllegalArgument { message, unsupported: false }
}

struct Affix {
    text: String,
    multiplier: u32,
    /// Places in `text` where an unquoted `%`, per mille or `-` stands. The JVM tells them from quoted ones (probe P38).
    signs: Vec<usize>,
}

impl Affix {
    fn is_same_as(&self, other: &Affix) -> bool {
        self.text == other.text && self.signs == other.signs
    }
}

/// Reads literal text up to an unquoted character of `stop` or the end.
fn affix(chars: &[char], at: &mut usize, stop: &[char], pattern: &str) -> Result<Affix, IllegalArgument> {
    let mut a = Affix { text: String::new(), multiplier: 1, signs: Vec::new() };
    let mut quoted = false;
    while let Some(&c) = chars.get(*at) {
        if c == '\'' {
            if chars.get(*at + 1) == Some(&'\'') {
                a.text.push('\'');
                *at += 2;
                continue;
            }
            quoted = !quoted;
        } else if quoted {
            a.text.push(c);
        } else if stop.contains(&c) {
            break;
        } else {
            if matches!(c, '%' | '\u{2030}' | '-') {
                a.signs.push(a.text.len());
            }
            match c {
                '%' | '\u{2030}' => {
                    if a.multiplier != 1 {
                        return Err(illegal(format!("Too many percent/per mille characters in pattern \"{pattern}\"")));
                    }
                    a.multiplier = if c == '%' { 100 } else { 1000 };
                    a.text.push(c);
                }
                '\u{a4}' => return Err(unsupported("currency sign", pattern)),
                _ => a.text.push(c),
            }
        }
        *at += 1;
    }
    if quoted {
        return Err(unsupported("open quote", pattern));
    }
    Ok(a)
}

pub(crate) fn parse(pattern: &str) -> Result<DecimalFormat, IllegalArgument> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut at = 0;
    const NUMBER: [char; 4] = ['#', '0', ',', '.'];
    let prefix = affix(&chars, &mut at, &['#', '0', ',', '.', ';'], pattern)?;

    // The number: '#', then '0', with ',' between; behind the point '0', then '#'.
    let (mut hashes, mut zeros, mut group) = (0u32, 0u32, None::<u32>);
    while let Some(&c) = chars.get(at) {
        match c {
            '#' if zeros == 0 => hashes += 1,
            '0' => zeros += 1,
            ',' => group = Some(0),
            _ => break,
        }
        if c != ',' {
            group = group.map(|g| g + 1);
        }
        at += 1;
    }
    let (mut fraction_zeros, mut fraction_hashes) = (0u32, 0u32);
    let point = chars.get(at) == Some(&'.');
    if point {
        at += 1;
        while let Some(&c) = chars.get(at) {
            match c {
                '0' if fraction_hashes == 0 => fraction_zeros += 1,
                '#' => fraction_hashes += 1,
                _ => break,
            }
            at += 1;
        }
    }
    if hashes + zeros + fraction_zeros + fraction_hashes == 0 {
        return Err(unsupported("no digit", pattern));
    }
    if chars.get(at).is_some_and(|c| NUMBER.contains(c)) || group == Some(0) {
        if chars[at..].iter().any(|c| NUMBER.contains(c)) && !chars.get(at).is_some_and(|c| NUMBER.contains(c)) {
            return Err(unsupported("second number part", pattern));
        }
        return Err(illegal(format!("Malformed pattern \"{pattern}\"")));
    }
    if chars.get(at) == Some(&'E') {
        return Err(unsupported("exponent", pattern));
    }
    // Probe P33: a digit is shown where the pattern has none on one side of the point, and then the point always.
    let always_point = point && (hashes + zeros == 0 || fraction_zeros + fraction_hashes == 0);
    let (min_fraction, max_fraction) = if hashes + zeros == 0 {
        (fraction_zeros.max(1), fraction_zeros + fraction_hashes)
    } else {
        (fraction_zeros, fraction_zeros + fraction_hashes)
    };
    if point && zeros == 0 && hashes > 0 && fraction_zeros == 0 {
        zeros = 1;
    }
    let suffix = affix(&chars, &mut at, &['#', '0', ',', '.', ';'], pattern)?;
    if chars.get(at).is_some_and(|c| NUMBER.contains(c)) {
        return Err(unsupported("second number part", pattern));
    }
    if prefix.multiplier != 1 && suffix.multiplier != 1 {
        return Err(illegal(format!("Too many percent/per mille characters in pattern \"{pattern}\"")));
    }
    let mut negative_prefix = format!("-{}", prefix.text);
    let mut negative_suffix = suffix.text.clone();
    if chars.get(at) == Some(&';') && at + 1 < chars.len() {
        at += 1;
        // Only prefix and suffix of the negative subpattern count.
        let p = affix(&chars, &mut at, &['#', '0', ',', '.', ';'], pattern)?;
        while chars.get(at).is_some_and(|c| NUMBER.contains(c)) {
            at += 1;
        }
        let s = affix(&chars, &mut at, &['#', '0', ',', '.', ';'], pattern)?;
        if p.multiplier != 1 && s.multiplier != 1 {
            return Err(illegal(format!("Too many percent/per mille characters in pattern \"{pattern}\"")));
        }
        if at < chars.len() || s.text.contains('E') {
            return Err(unsupported("second number part", pattern));
        }
        // One with the affixes of the positive subpattern leaves the default, as an empty one does.
        if !p.is_same_as(&prefix) || !s.is_same_as(&suffix) {
            negative_prefix = p.text;
            negative_suffix = s.text;
        }
    }
    Ok(DecimalFormat::from_parts(Parts {
        prefix: prefix.text,
        suffix: suffix.text,
        negative_prefix,
        negative_suffix,
        multiplier: prefix.multiplier * suffix.multiplier,
        min_whole: zeros,
        min_fraction,
        max_fraction,
        group: group.unwrap_or(0),
        always_point,
    }))
}
