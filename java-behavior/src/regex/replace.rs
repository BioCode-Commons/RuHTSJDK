// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// REP6–40. Tokenize at first use so bad references are harmless without a hit.
use crate::regex::{Failure, Pattern};
use std::ops::ControlFlow;

pub(crate) enum Replacement {
    All,
    First,
    Literal,
}

enum Part {
    Text(Vec<u16>),
    Group(usize),
}
fn illegal(msg: impl Into<String>) -> Failure {
    Failure {
        class: "java.lang.IllegalArgumentException",
        message: msg.into(),
    }
}
impl Pattern {
    fn replacement(&self, s: &str) -> Result<Vec<Part>, Failure> {
        let mut fields = Vec::new();
        let mut text = String::new();
        let mut chars = s.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => text.push(
                    chars
                        .next()
                        .ok_or_else(|| illegal("character to be escaped is missing"))?,
                ),
                '$' => {
                    if !text.is_empty() {
                        fields.push(Part::Text(text.encode_utf16().collect()));
                        text.clear()
                    }
                    let index = match chars.next() {
                        None => {
                            return Err(illegal("Illegal group reference: group index is missing"))
                        }
                        Some('{') => {
                            let mut name = String::new();
                            while let Some(&c) = chars.peek().filter(|c| c.is_ascii_alphanumeric())
                            {
                                name.push(c);
                                chars.next();
                            }
                            if name.is_empty() {
                                return Err(illegal("named capturing group has 0 length name"));
                            }
                            if chars.next() != Some('}') {
                                return Err(illegal(
                                    "named capturing group is missing trailing '}'",
                                ));
                            }
                            if name.as_bytes()[0].is_ascii_digit() {
                                return Err(illegal(format!(
                                    "capturing group name {{{name}}} starts with digit character"
                                )));
                            }
                            *self
                                .names
                                .get(&name)
                                .ok_or_else(|| illegal(format!("No group with name {{{name}}}")))?
                        }
                        Some(d @ '0'..='9') => {
                            let mut n = d as usize - 48;
                            while let Some(k) = chars.peek().and_then(|c| c.to_digit(10)) {
                                let next = n.saturating_mul(10).saturating_add(k as usize);
                                if next > self.groups {
                                    break;
                                }
                                n = next;
                                chars.next();
                            }
                            if n > self.groups {
                                return Err(Failure {
                                    class: "java.lang.IndexOutOfBoundsException",
                                    message: format!("No group {n}"),
                                });
                            }
                            n
                        }
                        _ => return Err(illegal("Illegal group reference")),
                    };
                    fields.push(Part::Group(index))
                }
                c => text.push(c),
            }
        }
        if !text.is_empty() {
            fields.push(Part::Text(text.encode_utf16().collect()))
        }
        Ok(fields)
    }
    pub(crate) fn replace(
        &self,
        input: &str,
        s: &str,
        mode: Replacement,
    ) -> Result<String, Failure> {
        let units: Vec<_> = input.encode_utf16().collect();
        let mut out = Vec::new();
        let mut prev = 0;
        let mut fields = None;
        self.visit(input, |groups| {
            if fields.is_none() {
                fields = Some(if matches!(mode, Replacement::Literal) {
                    vec![Part::Text(s.encode_utf16().collect())]
                } else {
                    self.replacement(s)?
                })
            }
            if let Some((a, b)) = groups[0] {
                out.extend_from_slice(&units[prev..a]);
                prev = b;
                for field in fields.iter().flatten() {
                    match field {
                        Part::Text(v) => out.extend_from_slice(v),
                        Part::Group(n) => {
                            if let Some((l, r)) = groups[*n] {
                                out.extend_from_slice(&units[l..r])
                            }
                        }
                    }
                }
            }
            // Matcher.replaceFirst and replace-first. Copy the remaining
            // input directly. A later search could itself throw (GRA5).
            Ok(if matches!(mode, Replacement::First) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            })
        })?;
        out.extend_from_slice(&units[prev..]);
        String::from_utf16(&out).map_err(|_| Failure::own("replacement divides a surrogate pair"))
    }
}
