// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

use crate::regex::{program::*, replace::Replacement, search::Search};
use std::collections::HashMap;
use std::ops::ControlFlow;
/// Java exception class and message. An empty class identifies a local limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub class: &'static str,
    pub message: String,
}
impl Failure {
    pub(crate) fn own(message: &str) -> Self {
        Self {
            class: "",
            message: message.into(),
        }
    }
}
/// Half-open UTF-16 ranges, starting with the entire match.
/// An unset capture is distinct from an empty one.
pub type Spans = Vec<Option<(usize, usize)>>;
/// An immutable compiled expression. Matching state is local to each call.
#[derive(Debug, Clone)]
pub struct Pattern {
    pub(crate) masks: Vec<u128>,
    pub(crate) code: Vec<Op>,
    pub(crate) groups: usize,
    pub(crate) names: HashMap<String, usize>,
    pub(crate) lists: Vec<[u128; 2]>,
    pub(crate) sets: Vec<Vec<Member>>,
    pub(crate) straight: Option<crate::regex::straight::Straight>,
    pub(crate) following: usize,
    pub(crate) compact: bool,
    pub(crate) minimum: usize,
    pub(crate) wide: bool,
}
impl Pattern {
    /// Parse an expression with embedded flags.
    pub fn compile(expression: &str) -> Result<Self, Failure> {
        crate::regex::parse::compile(expression)
    }

    /// Match the entire input, returning UTF-16 positions.
    pub fn matches_at(&self, input: &str) -> Result<Option<Spans>, Failure> {
        // A single character test consumes one scalar (PRE, props-scalar).
        // Avoid allocating the UTF-16 input and search log for this case.
        if let [Op::One(t, f)] = self.code.as_slice() {
            let mut scalars = input.chars();
            let Some(c) = scalars.next() else {
                return Ok(None);
            };
            if scalars.next().is_some() {
                return Ok(None);
            }
            let hit = if c.is_ascii() {
                self.masks[0] & (1u128 << c as u32) != 0
            } else {
                self.accepts(*t, c as u32, *f)
            };
            return Ok(hit.then(|| vec![Some((0, c.len_utf16()))]));
        }
        let mut search = Search::new(self, input);
        Ok(search.run(0, true)?.then_some(search.groups))
    }

    /// Match a prefix at offset zero.
    pub fn looking_at(&self, input: &str) -> Result<Option<Spans>, Failure> {
        let mut search = Search::new(self, input);
        Ok(search.run(0, false)?.then_some(search.groups))
    }

    /// Match the entire input and borrow the captured substrings.
    pub fn matches<'t>(&self, input: &'t str) -> Result<Option<Vec<Option<&'t str>>>, Failure> {
        if let Some(plan) = &self.straight {
            if input.is_ascii() {
                return Ok(plan.captures(input));
            }
        }
        let mut search = Search::new(self, input);
        if !search.run(0, true)? {
            return Ok(None);
        }
        search
            .groups
            .iter()
            .map(|span| span.map(|(a, b)| search.s.slice(a, b)).transpose())
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    /// Return all successive non-overlapping matches.
    pub fn find_all(&self, input: &str) -> Result<Vec<Spans>, Failure> {
        let mut out = vec![];
        self.visit(input, |row| {
            out.push(row.clone());
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(out)
    }

    /// Expand replacement references at each match.
    pub fn replace_all(&self, input: &str, replacement: &str) -> Result<String, Failure> {
        self.replace(input, replacement, Replacement::All)
    }

    /// Expand replacement references at the first match only.
    /// Without a match, return the input unchanged and ignore the replacement.
    pub fn replace_first(&self, input: &str, replacement: &str) -> Result<String, Failure> {
        self.replace(input, replacement, Replacement::First)
    }

    /// Insert the replacement verbatim at each match.
    pub fn replace_all_literal(&self, input: &str, replacement: &str) -> Result<String, Failure> {
        self.replace(input, replacement, Replacement::Literal)
    }
}
