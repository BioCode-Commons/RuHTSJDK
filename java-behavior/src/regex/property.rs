// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// PRE, PRO, PRN, CAS41–49 and props-scalar. Low five bits are Character.getType.
use crate::regex::unicode::facts;
#[derive(Debug, Clone, Copy)]
pub enum Property {
    Types(u32),
    Bits(u64),
    Script(u64),
    Block(u64),
    Ascii(&'static str),
    Latin,
    Any,
    Space,
    Word,
    Blank,
    Graph,
    Print,
    Hex,
    Alnum,
    Join,
    Nonchar,
    Horizontal,
    Vertical,
}
use Property::*;
pub fn word(x: u32) -> bool {
    Word.has(x)
}
pub fn vertical(x: u32) -> bool {
    matches!(x, 10..=13 | 133 | 0x2028 | 0x2029)
}
impl Property {
    // answers/literal-advance, pair-steps. Applies both inside and
    // outside brackets. Complements advance by scalar independently.
    pub fn wide(self) -> bool {
        !matches!(self, Ascii(_) | Latin | Horizontal | Vertical)
    }
    pub fn has(self, x: u32) -> bool {
        let f = facts(x);
        let t = f & 31;
        match self {
            Types(m) => m & (1 << t) != 0,
            Bits(m) => f & m != 0 || m == 96 && t == 3,
            Script(s) => (f >> 16) & 255 == s,
            Block(s) => f >> 24 == s,
            Latin => x < 256,
            Any => true,
            Ascii(s) => {
                if x >= 128 {
                    return false;
                }
                let c = x as u8;
                match s {
                    "Lower" => c.is_ascii_lowercase(),
                    "Upper" => c.is_ascii_uppercase(),
                    "Alpha" => c.is_ascii_alphabetic(),
                    "Digit" => c.is_ascii_digit(),
                    "Alnum" => c.is_ascii_alphanumeric(),
                    "Punct" => c.is_ascii_punctuation(),
                    "Graph" => c.is_ascii_graphic(),
                    "Print" => c.is_ascii_graphic() || c == 32,
                    "Blank" => matches!(c, 9 | 32),
                    "Cntrl" => c.is_ascii_control(),
                    "XDigit" => c.is_ascii_hexdigit(),
                    "Space" => matches!(c, 9..=13 | 32),
                    "Word" => c.is_ascii_alphanumeric() || c == 95,
                    _ => true,
                }
            }
            Space => matches!(t, 12..=14) || matches!(x, 9..=13 | 133),
            Word => f & 128 != 0 || matches!(t, 6..=9 | 23) || Join.has(x),
            Blank => t == 12 || x == 9,
            Graph => !matches!(t, 0 | 12..=15 | 19),
            Print => Graph.has(x) || t == 12,
            Hex => t == 9 || matches!(x,65..=70|97..=102|0xff21..=0xff26|0xff41..=0xff46),
            Alnum => t == 9 || f & 128 != 0,
            Join => matches!(x, 0x200c | 0x200d),
            Nonchar => x & 65535 >= 65534 || (0xfdd0..=0xfdef).contains(&x),
            Horizontal => matches!(
                x,
                9 | 32 | 160 | 0x1680 | 0x180e | 0x2000..=0x200a | 0x202f | 0x205f | 0x3000
            ),
            Vertical => vertical(x),
        }
    }
}
fn alias(s: &str, block: bool) -> Option<Property> {
    let lines = if block {
        include_str!("data/UnicodeBlock.txt")
    } else {
        include_str!("data/UnicodeScript.txt")
    };
    for row in lines.lines() {
        let (k, v) = row.split_once('\t')?;
        if k.eq_ignore_ascii_case(s) {
            let n = v.parse().ok()?;
            return Some(if block { Block(n) } else { Script(n) });
        }
    }
    None
}
fn category(s: &str, i: bool) -> Option<Property> {
    const CATS:&str="Cn Lu Ll Lt Lm Lo Mn Me Mc Nd Nl No Zs Zl Zp Cc Cf -- Co Cs Pd Ps Pe Pc Po Sm Sc Sk So Pi Pf";
    let mut mask = 0;
    for (t, k) in CATS.split(' ').enumerate() {
        if k != "--" && (k == s || s.len() == 1 && k.starts_with(s)) {
            mask |= 1 << t
        }
    }
    if mask != 0 {
        return Some(Types(if i && mask & 14 != 0 { mask | 14 } else { mask }));
    }
    Some(match s {
        "LC" => Types(14),
        "LD" | "javaLetterOrDigit" => Types(62 | 512),
        "L1" => Latin,
        "all" => Any,
        "javaLowerCase" | "javaUpperCase" | "javaTitleCase" if i => Bits(96),
        "javaLowerCase" => Bits(32),
        "javaUpperCase" => Bits(64),
        "javaTitleCase" => Types(8),
        "javaAlphabetic" => Bits(128),
        "javaIdeographic" => Bits(256),
        "javaDefined" => Types(!1),
        "javaDigit" => Types(512),
        "javaLetter" => Types(62),
        "javaJavaIdentifierStart" => Bits(512),
        "javaJavaIdentifierPart" => Bits(1024),
        "javaUnicodeIdentifierStart" => Bits(2048),
        "javaUnicodeIdentifierPart" => Bits(4096),
        "javaIdentifierIgnorable" => Bits(8192),
        "javaSpaceChar" => Types(7 << 12),
        "javaWhitespace" => Bits(16384),
        "javaISOControl" => Types(1 << 15),
        "javaMirrored" => Bits(32768),
        _ => return None,
    })
}
fn binary(s: &str, i: bool) -> Option<Property> {
    Some(match s.to_ascii_uppercase().as_str() {
        "ALPHABETIC" => Bits(128),
        "IDEOGRAPHIC" => Bits(256),
        "LETTER" => Types(62),
        "LOWERCASE" | "UPPERCASE" | "TITLECASE" if i => Bits(96),
        "LOWERCASE" => Bits(32),
        "UPPERCASE" => Bits(64),
        "TITLECASE" => Types(8),
        // Round 3 broken, PRO7, Unicode 13 PropertyValueAliases (gc=P).
        "PUNCTUATION" => Types(31 << 20 | 3 << 29),
        "CONTROL" => Types(1 << 15),
        "WHITE_SPACE" | "WHITESPACE" => Space,
        "DIGIT" => Types(512),
        "HEX_DIGIT" | "HEXDIGIT" => Hex,
        "JOIN_CONTROL" | "JOINCONTROL" => Join,
        "NONCHARACTER_CODE_POINT" | "NONCHARACTERCODEPOINT" => Nonchar,
        "ASSIGNED" => Types(!1),
        "WORD" => Word,
        _ => return posix(s, i, true),
    })
}
// answers/property-aliases. Is selects the Unicode interpretation
// independent of U. enum-names and posix-forms distinguish ASCII,
// which always requires exact spelling, from the other POSIX names.
fn posix(s: &str, i: bool, u: bool) -> Option<Property> {
    const POSIX: [&str; 13] = [
        "Lower", "Upper", "ASCII", "Alpha", "Digit", "Alnum", "Punct", "Graph", "Print", "Blank",
        "Cntrl", "XDigit", "Space",
    ];
    let k = POSIX
        .into_iter()
        .find(|&k| k == s || u && k != "ASCII" && k.eq_ignore_ascii_case(s))?;
    if !u {
        return Some(Ascii(if i && matches!(k, "Lower" | "Upper") {
            "Alpha"
        } else {
            k
        }));
    }
    Some(match k {
        "Lower" | "Upper" if i => Bits(96),
        "Lower" => Bits(32),
        "Upper" => Bits(64),
        "Alpha" => Bits(128),
        "Digit" => Types(512),
        "Alnum" => Alnum,
        "Punct" => Types(31 << 20 | 3 << 29),
        "Graph" => Graph,
        "Print" => Print,
        "Blank" => Blank,
        "Cntrl" => Types(1 << 15),
        "XDigit" => Hex,
        "Space" => Space,
        _ => Ascii(k),
    })
}
pub fn resolve(s: &str, i: bool, u: bool) -> Result<Property, String> {
    if let Some((k, v)) = s.split_once('=') {
        // Round 3 broken. Full lowercase expands dotted I in the key
        // (Unicode SpecialCasing). Preserve the original value.
        let key = crate::regex::unicode::lowercase_key(k);
        return match key.as_str() {
            "sc" | "script" => alias(v, false),
            "blk" | "block" => alias(v, true),
            "gc" | "general_category" => category(v, i).or_else(|| posix(v, i, false)),
            _ => None,
        }
        .ok_or_else(|| format!("Unknown Unicode property {{name=<{key}>, value=<{v}>}}"));
    }
    let found = if let Some(v) = s.strip_prefix("In") {
        alias(v, true)
    } else if let Some(v) = s.strip_prefix("Is") {
        binary(v, i)
            .or_else(|| category(v, i))
            .or_else(|| alias(v, false))
    } else {
        posix(s, i, u).or_else(|| category(s, i))
    };
    found.ok_or_else(|| format!("Unknown character property name {{{s}}}"))
}
