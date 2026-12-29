// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// GRP, FLG and COM distinguish raw group markers from spaced flags.
// QNT21–43 and QSQ fix count limits and modifier order.
use super::*;
impl Reader<'_> {
    pub(super) fn header(&mut self) -> Result<Option<Wrap>> {
        let mut name = None;
        if self.take('?') {
            match self.raw() {
                // answers/diagnostic-end distinguishes raw $ and @ from flags.
                Some('$' | '@') => return Err(self.err("Unknown group type", self.p)),
                Some('>') => {
                    self.p += 1;
                    return Ok(Some(Wrap::Probe(Probe::Atomic)));
                }
                Some(c @ ('=' | '!')) => {
                    self.p += 1;
                    return Ok(Some(Wrap::Probe(Probe::Ahead(c == '!'))));
                }
                Some('<') => {
                    self.p += 1;
                    if let Some(c @ ('=' | '!')) = self.peek() {
                        self.p += 1;
                        return Ok(Some(Wrap::Probe(Probe::Behind(c == '!', 0, 0, false))));
                    }
                    let s = self.name()?;
                    if self.out.names.contains_key(&s) {
                        return Err(self.err(
                            format!("Named capturing group <{s}> is already defined"),
                            self.p - 1,
                        ));
                    }
                    name = Some(s)
                }
                _ => {
                    let mut remove = false;
                    loop {
                        let bits = match self.peek() {
                            Some(':') => {
                                self.p += 1;
                                return Ok(Some(Wrap::Group(0)));
                            }
                            Some(')') => {
                                self.p += 1;
                                return Ok(None);
                            }
                            Some('-') if !remove => {
                                remove = true;
                                self.p += 1;
                                continue;
                            }
                            Some('i') => I,
                            Some('u') => U,
                            Some('U') => CLASS | U,
                            Some('s') => S,
                            Some('d') => D,
                            Some('m') => M,
                            Some('c') => 0,
                            Some('x') => X,
                            _ => return Err(self.err("Unknown inline modifier", self.p)),
                        };
                        self.p += 1;
                        if remove {
                            self.flags &= !bits
                        } else {
                            self.flags |= bits
                        }
                    }
                }
            }
        }
        self.out.groups += 1;
        if let Some(s) = name {
            self.out.names.insert(s, self.out.groups);
        }
        Ok(Some(Wrap::Group(self.out.groups)))
    }
    pub(super) fn name(&mut self) -> Result<String> {
        let mut s = String::new();
        if !self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            return Err(self.err(
                "capturing group name does not start with a Latin letter",
                self.p,
            ));
        }
        while let Some(c) = self.peek().filter(|c| c.is_ascii_alphanumeric()) {
            s.push(c);
            self.p += 1
        }
        if !self.take('>') {
            return Err(self.err("named capturing group is missing trailing '>'", self.p));
        }
        Ok(s)
    }
    pub(super) fn count(&mut self) -> Result<usize> {
        let mut n = 0usize;
        while let Some(d) = self.peek().and_then(|x| x.to_digit(10)) {
            n = n.saturating_mul(10usize).saturating_add(d as usize);
            if n > MAX {
                return Err(self.err("Illegal repetition range", self.p));
            }
            self.p += 1
        }
        Ok(n)
    }
    pub(super) fn quantifier(&mut self) -> Result<Option<Repeat>> {
        let mut explicit_limit = false;
        let (min, max) = match self.peek() {
            Some('?') => {
                self.p += 1;
                (0, 1)
            }
            Some('*') => {
                self.p += 1;
                (0, MAX)
            }
            Some('+') => {
                self.p += 1;
                (1, MAX)
            }
            Some('{') => {
                self.p += 1;
                if !self.raw().is_some_and(|c| c.is_ascii_digit()) {
                    return Err(self.err("Illegal repetition", self.p));
                }
                let n = self.count()?;
                let m = if self.take(',') {
                    if self.peek() == Some('}') {
                        MAX
                    } else {
                        explicit_limit = true;
                        self.count()?
                    }
                } else {
                    explicit_limit = true;
                    n
                };
                if !self.take('}') {
                    return Err(self.err("Unclosed counted closure", self.p));
                }
                if n > m {
                    return Err(self.err("Illegal repetition range", self.p - 1));
                }
                (n, m)
            }
            _ => return Ok(None),
        };
        let mode = if self.take('?') {
            Mode::Lazy
        } else if self.take('+') {
            Mode::Keep
        } else {
            Mode::Greedy
        };
        Ok(Some(Repeat {
            min,
            max,
            mode,
            commit: false,
            capture: 0,
            memo: 0,
            scalar: false,
            explicit_limit,
            group: false,
        }))
    }
}
