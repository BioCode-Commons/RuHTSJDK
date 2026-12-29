//! The regular expressions of JavaScript, where Nashorn has other answers than
//! the script engine.
//!
//! Nashorn follows ECMAScript 5.1 apart from some corners. [`Shape::of`] reads the
//! text of an expression. Each of its elements must be known to be the same in both,
//! see [`forms`]. For combinations of elements there are rules here. The answer of
//! Nashorn is given where one rule explains it. Otherwise the script ends with the
//! reason, because another result would go unnoticed.

use super::{
    forms::{
        self, Element, Places, AHEAD, ANY_CASE, BEHIND, BEHIND_EMPTY, CLASS, COUNTED, GROUP, LINES,
        LOOP, NOT_AHEAD, RANGE, REFERENCED,
    },
    globals::{at, function_of, hidden, wrap},
    host::{argument, stop_unavailable, type_error, uses},
};
use boa_engine::{
    js_string,
    object::{
        builtins::{JsFunction, JsRegExp},
        FunctionObjectBuilder, JsObject,
    },
    property::PropertyDescriptor,
    Context, JsError, JsNativeError, JsResult, JsString, JsSymbol, JsValue, NativeFunction,
};
use java_behavior::regex::Pattern;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashMap},
    fmt::Write,
    ops::{Range, RangeInclusive},
    rc::Rc,
    sync::LazyLock,
};

/// What an expression has that Nashorn treats in its own way.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Shape {
    /// Nashorn throws a SyntaxError, for this reason.
    pub(super) rejected: Option<&'static str>,
    /// The engine throws one and Nashorn doesn't, for this reason.
    pub(super) only_accepted_there: Option<&'static str>,
    /// Nashorn can find another match, for this reason.
    unlike: Option<&'static str>,
    /// The same with the flag `i` alone, and with the flag `m` alone.
    unlike_in_any_case: Option<&'static str>,
    unlike_in_lines: Option<&'static str>,
    /// It has `\b` or `\B`, which know letters beyond ASCII in Nashorn.
    boundaries: bool,
    /// The engine would mix up its loops. They are written in another way.
    rewritten: bool,
    /// It can match the empty text.
    empty: bool,
    /// It has `\b` and can match the empty text.
    splits_words: bool,
    /// It has `^` or `\B` in a condition `(?!...)` and can match the empty text.
    splits_ends: bool,
    /// It has `^`, which with the flag `m` never matches at the end of a text in
    /// Nashorn.
    lines: bool,
    /// It has `\s` or `\S`, for which U+180E is a space in Nashorn.
    spaces: bool,
    /// It names a letter whose other case is disputed.
    disputed: bool,
    /// Groups that can have a text in Nashorn when they have none here: the one
    /// of an earlier round, or the empty text of an optional part.
    kept: BTreeSet<usize>,
    /// It has a group that Nashorn matches once more with the empty text.
    renewed: bool,
    /// The groups of a condition `(?=...)` and those after it. Nashorn drops a
    /// group that starts before an earlier one.
    ahead: Vec<[Range<usize>; 2]>,
    /// The expression in pieces, if it isn't run as it is written.
    pieces: Vec<Piece>,
}

#[derive(Clone, Debug, PartialEq)]
enum Piece {
    /// A part of the expression as it is written.
    Same(Range<usize>),
    /// Something else.
    Other(&'static str),
    /// `\b` or `\B`
    Boundary { other: bool },
    /// `\W` in a class
    NotWord,
}

/// `\W` in a class with the flag `i`. The engine would add `k` and `s`, which are
/// other cases of U+212A and U+017F. A text with these two doesn't get here.
const NOT_WORD: &str = r"\x00-\x2f\x3a-\x40\x5b-\x5e\x60\x7b-\u017e\u0180-\u2129\u212b-\uffff";

/// The engine rejects parentheses inside of each other beyond this depth.
const MOST_DEEP: usize = 256;

/// An expression of nested loops can grow when it is written in another way.
const MOST_PIECES: usize = 1000;

/// Nashorn can fail to match a part that has a group and matches the empty text
/// if it must be repeated at least once. With `+` this begins with some size of
/// the part, which depends on the symbols and the flags. Up to this size, as in
/// `(\w*)+`, it never happens.
const MOST_SIMPLE: usize = 3;

/// Nashorn rejects a count above this one, or takes another one for it.
const MOST_ROUNDS: usize = 100_000;

const EMPTY_FIRST: &str = "a repeated part that tries the empty text before others";
const EMPTY_GROUP: &str = "a repeated part with a group that can match the empty text";
const EMPTY_COUNTED: &str =
    "a count for a part that matches the empty text first or only in some places";
const NESTED: &str = "repeated parts inside of each other that the script engine mixes up";
const LAZY: &str = "a quantifier for a part that ends with a lazy +";
const WITHOUT_TEXT: &str = "a reference to a group that can be without a text";
const ITSELF: &str = "a reference to a group inside of this group";
const LATER: &str = "a quantifier for a reference to a group that has no text yet";
const GROUPS: &str = "groups that Nashorn fills in another way";
const SPACE: &str = "\\s or \\S for a text with U+180E";
const CASE: &str = "the flag i and a letter whose other case Nashorn doesn't know";
const SPLIT: &str = "a condition as the separator at the end of a text";
const LAST_MATCH: &str = "split at the empty text in a script with RegExp.$1 or its like";
const COUNT_AT_GROUP: &str =
    "a count for a condition or behind another quantifier, and a group right behind it";
const LINE: &str = "^ and the flag m for a text that ends with a line break";

impl Shape {
    pub(super) fn of(expression: &[u16]) -> Self {
        if count_groups(expression).1 > MOST_DEEP {
            return Self::default();
        }
        let (shape, nested) = Self::read(expression, BTreeSet::new());
        if nested.is_empty() {
            return shape;
        }
        let (mut shape, _) = Self::read(expression, nested);
        shape.rewritten = true;
        shape
    }

    /// Read an expression in which the loops at `nested` must be written in
    /// another way. The result has the places of such loops.
    fn read(expression: &[u16], nested: BTreeSet<usize>) -> (Self, BTreeSet<usize>) {
        let rewrites = !nested.is_empty();
        let mut reader = Reader {
            text: expression,
            groups: count_groups(expression).0,
            rewrite: nested,
            ..Reader::default()
        };
        let whole = reader.choice();
        while reader.at < expression.len() {
            // The engine rejects it.
            reader.at += 1;
            reader.meet(Element::LoneParenthesis);
            reader.choice();
        }
        let end = reader.opened + 1;
        for [_, after] in &mut reader.shape.ahead {
            after.end = end;
        }
        reader.shape.ahead.retain(|[_, after]| !after.is_empty());
        reader.shape.empty = whole.empty;
        reader.shape.splits_words &= whole.empty;
        reader.shape.splits_ends &= whole.empty;
        reader.copy();
        reader.compare_with_forms();
        if rewrites || reader.shape.boundaries || reader.shape.rewritten {
            reader.shape.pieces = reader.pieces;
        }
        (reader.shape, reader.nested)
    }

    /// Whether the engine and Nashorn agree for every text with these flags.
    pub(super) fn is_plain(&self, flags: &str) -> bool {
        let usual = Self {
            lines: self.lines && !flags.contains('m'),
            unlike_in_any_case: self.unlike_in_any_case,
            unlike_in_lines: self.unlike_in_lines.filter(|_| !flags.contains('m')),
            empty: self.empty,
            ..Self::default()
        };
        !flags.contains('i') && *self == usual
    }

    /// Whether the groups of some match can be others in Nashorn.
    fn has_other_groups(&self) -> bool {
        self.renewed || !self.kept.is_empty() || !self.ahead.is_empty()
    }

    /// Whether the groups of a match can be others in Nashorn.
    fn other_groups(&self, has_text: impl Fn(usize) -> bool) -> bool {
        let any = |groups: &Range<usize>| groups.clone().any(&has_text);
        self.renewed
            || !self.kept.iter().copied().all(&has_text)
            || self.ahead.iter().any(|sides| sides.iter().all(any))
    }
}

/// The number of groups, and how deep parentheses are inside of each other.
fn count_groups(text: &[u16]) -> (usize, usize) {
    let text: Vec<_> = text.iter().copied().map(symbol).collect();
    let (mut groups, mut depth, mut deepest) = (0, 0_usize, 0);
    let (mut in_class, mut at) = (false, 0);
    while let Some(c) = text.get(at) {
        match c {
            '\\' => at += 1,
            '[' => in_class = true,
            ']' => in_class = false,
            '(' if !in_class => {
                groups += usize::from(text.get(at + 1) != Some(&'?'));
                depth += 1;
                deepest = deepest.max(depth);
            }
            ')' if !in_class => depth = depth.saturating_sub(1),
            _ => {}
        }
        at += 1;
    }
    (groups, deepest)
}

/// What is known of a part of an expression.
#[derive(Clone, Copy)]
struct Part {
    /// It can match the empty text.
    empty: bool,
    /// It tries the empty text only after everything else.
    empty_last: bool,
    /// It is `x+?`, perhaps in parentheses without a group.
    lazy: bool,
    /// It can match a text in several ways, whatever follows.
    varies: bool,
    /// What a match can begin with, if it isn't empty.
    first: Letters,
    /// It can match in another way, but only up to a place before one of these.
    again: Letters,
    /// It has a condition such as `\b`, `$` or `(?=a)`.
    conditional: bool,
    /// The number of its symbols, conditions, groups, choices and quantifiers.
    /// What has a count has the size of all rounds.
    size: usize,
}

impl Part {
    const fn one_of(first: Letters) -> Self {
        Self { first, ..LETTER }
    }

    /// Whether it can match a second time from the same place on when what comes
    /// after it doesn't match.
    fn has_other_ways(&self) -> bool {
        self.varies || self.again != Letters::NONE
    }
}

/// A set that has at least the symbols in question: those of ASCII one by one,
/// and all others together.
#[derive(Clone, Copy, PartialEq)]
struct Letters {
    ascii: u128,
    others: bool,
}

impl Letters {
    const NONE: Self = Self::new(0, false);
    const ALL: Self = Self::new(u128::MAX, true);
    const DIGITS: Self = Self::new(0x03ff << b'0', false);
    const CAPITALS: u128 = 0x03ff_ffff << b'A';
    const WORD: Self = Self::new(
        Self::DIGITS.ascii | Self::CAPITALS | Self::CAPITALS << 32 | 1 << b'_',
        false,
    );
    /// From the tabulator to the carriage return, and the space.
    const SPACES: Self = Self::new(0x1f << b'\t' | 1 << b' ', true);

    const fn new(ascii: u128, others: bool) -> Self {
        Self { ascii, others }
    }

    fn of(c: char) -> Self {
        match u8::try_from(c) {
            Ok(code) if code.is_ascii() => Self::new(1 << code, false),
            _ => Self::new(0, true),
        }
    }

    fn with(self, other: Self) -> Self {
        Self::new(self.ascii | other.ascii, self.others || other.others)
    }

    fn meets(self, other: Self) -> bool {
        self.ascii & other.ascii != 0 || self.others && other.others
    }

    /// Everything else, and all symbols beyond ASCII.
    fn without(self) -> Self {
        Self::new(!self.ascii, true)
    }

    /// From the first of its symbols to the last.
    fn filled(self) -> Self {
        if self.ascii == 0 {
            return self;
        }
        let end = if self.others {
            0
        } else {
            self.ascii.leading_zeros()
        };
        let ascii = u128::MAX << self.ascii.trailing_zeros() & u128::MAX >> end;
        Self::new(ascii, self.others)
    }

    /// Add what the flag `i` can add. U+0131, U+017F and U+212A belong to `i`,
    /// `s` and `k`.
    fn in_both_cases(self) -> Self {
        const SPECIAL: u128 = 1 << b'I' | 1 << b'S' | 1 << b'K';
        let capitals = (self.ascii | self.ascii >> 32) & Self::CAPITALS;
        let capitals = capitals | if self.others { SPECIAL } else { 0 };
        Self::new(
            self.ascii | capitals | capitals << 32,
            self.others || capitals & SPECIAL != 0,
        )
    }
}

const LETTER: Part = Part {
    empty: false,
    empty_last: true,
    lazy: false,
    varies: false,
    first: Letters::ALL,
    again: Letters::NONE,
    conditional: false,
    size: 1,
};
const NOTHING: Part = Part {
    empty: true,
    empty_last: true,
    lazy: false,
    varies: false,
    first: Letters::NONE,
    again: Letters::NONE,
    conditional: false,
    size: 1,
};
const CONDITION: Part = Part {
    conditional: true,
    ..NOTHING
};

enum Atom {
    Part(Part),
    /// `\b`, `(?=a)` and their like, to which Nashorn applies no quantifier.
    Condition(Part),
    /// A reference to a later group, or to one of a condition `(?!...)`. Nashorn
    /// leaves it out, and a quantifier then belongs to what is before it.
    Later,
}

struct Quantifier {
    least: usize,
    most: Option<usize>,
    lazy: bool,
}

/// Reads an expression once from the left to the right.
#[derive(Default)]
struct Reader<'t> {
    text: &'t [u16],
    at: usize,
    /// The elements so far, and where they are.
    met: Vec<(Element, Places)>,
    /// The elements of each group.
    members: Vec<Range<usize>>,
    /// Where the last reference to a group ends.
    reference: Option<usize>,
    /// Whether what follows is behind a reference, which can be empty.
    behind: Places,
    /// The last half of a surrogate pair: where it ends, whether it is a first
    /// half, and whether it is an escape.
    half: Option<(usize, bool, bool)>,
    /// All groups of the expression, and those that have begun so far.
    groups: usize,
    opened: usize,
    /// The groups around this place.
    around: Vec<usize>,
    /// Groups that have a text whenever a match gets to this place.
    set: BTreeSet<usize>,
    /// Groups of a condition `(?!...)`, which never keep a text.
    lost: BTreeSet<usize>,
    /// Groups that can have the empty text.
    empty: BTreeSet<usize>,
    /// Groups of a condition `(?=...)`.
    ahead: BTreeSet<usize>,
    /// The number of `^` and `\B`, which are true at the end of the empty text
    /// and can be false at the end of another one.
    starts: usize,
    /// The loops so far, by the place of their quantifier, whose rounds the
    /// engine miscounts if they are inside of another loop: it starts the count
    /// anew for each round of that loop and doesn't get back the old one when an
    /// earlier round matches in another way. If the rounds can be empty, it may
    /// never end. A round that can match in only one way does no harm: when the
    /// engine goes back into it, it doesn't get to its end again.
    counting: Vec<usize>,
    /// Those of them that are inside of another loop.
    nested: BTreeSet<usize>,
    /// The loops to write in another way.
    rewrite: BTreeSet<usize>,
    /// The expression up to `copied`.
    pieces: Vec<Piece>,
    copied: usize,
    shape: Shape,
}

impl Reader<'_> {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.text.get(self.at + ahead).copied().map(symbol)
    }

    /// Note an element that has been read.
    fn meet(&mut self, element: Element) {
        self.met.push((element, self.behind));
    }

    /// The elements from this one on are in such a place.
    fn mark(&mut self, from: usize, place: Places) {
        for (_, places) in &mut self.met[from..] {
            *places |= place;
        }
    }

    /// Note a symbol, which begins at `start` and is an escape or not.
    fn meet_symbol(&mut self, start: usize, unit: u16, element: Element) {
        let escaped = self.text[start] == u16::from(b'\\');
        if (0xD800..=0xDFFF).contains(&unit) {
            let before = self.half.replace((self.at, unit < 0xDC00, escaped));
            if let Some((_, first, before)) = before.filter(|(end, ..)| *end == start) {
                let both = match before || escaped {
                    true => Element::UnicodePair,
                    false if first && unit >= 0xDC00 => Element::Pair,
                    false => element,
                };
                if let Some((element, _)) = self.met.last_mut() {
                    *element = both;
                }
                return self.meet(both);
            }
        }
        let digit = match element {
            Element::Octal => matches!(
                self.text.get(start + 1).copied().map(symbol),
                Some('8' | '9')
            ),
            Element::Beyond | Element::EscapedBeyond => symbol(unit).is_numeric(),
            _ => false,
        };
        self.meet(match digit && self.reference == Some(start) {
            true => Element::MoreDigits,
            false => element,
        });
    }

    /// Find an element that isn't known to be the same in Nashorn.
    fn compare_with_forms(&mut self) {
        for (element, places) in std::mem::take(&mut self.met) {
            if element == Element::LoneParenthesis {
                // An unmatched parenthesis makes the whole expression a syntax
                // error in both engines, even when a count precedes a group.
                self.shape.only_accepted_there = None;
            }
            let allowed = forms::places_of(element);
            let name = element.name();
            if allowed.is_none_or(|allowed| places & !allowed != 0) {
                self.unlike(name);
            }
            let allowed = allowed.unwrap_or_default();
            if allowed & ANY_CASE == 0 {
                self.shape.unlike_in_any_case.get_or_insert(name);
            }
            if allowed & LINES == 0 {
                self.shape.unlike_in_lines.get_or_insert(name);
            }
        }
    }

    fn skip(&mut self, c: char) -> bool {
        let found = self.peek(0) == Some(c);
        self.at += usize::from(found);
        found
    }

    /// Add what has been read to the pieces.
    fn copy(&mut self) {
        self.copy_until(self.at);
    }

    fn copy_until(&mut self, end: usize) {
        if self.copied < end {
            self.pieces.push(Piece::Same(self.copied..end));
        }
        self.copied = self.at;
    }

    /// Add this in the place of what has been read since `start`.
    fn replace(&mut self, start: usize, piece: Piece) {
        self.copy_until(start);
        self.pieces.push(piece);
    }

    fn unlike(&mut self, reason: &'static str) {
        self.shape.unlike.get_or_insert(reason);
    }

    fn reject(&mut self, reason: &'static str) {
        self.shape.rejected.get_or_insert(reason);
    }

    /// Alternatives up to the end or to a closing parenthesis.
    fn choice(&mut self) -> Part {
        let before = self.set.clone();
        let mut whole = self.sequence();
        while self.skip('|') {
            let known = std::mem::replace(&mut self.set, before.clone());
            self.meet(Element::Choice);
            let next = self.sequence();
            self.set = &known & &self.set;
            whole = Part {
                empty: whole.empty || next.empty,
                empty_last: !whole.empty && next.empty_last,
                lazy: false,
                varies: whole.varies
                    || next.varies
                    || whole.empty
                    || next.empty
                    || whole.first.meets(next.first),
                first: whole.first.with(next.first),
                again: whole.again.with(next.again),
                conditional: whole.conditional || next.conditional,
                size: whole.size.saturating_add(next.size).saturating_add(1),
            };
        }
        whole
    }

    fn sequence(&mut self) -> Part {
        let mut whole = Part { size: 0, ..NOTHING };
        let start = self.at;
        while !matches!(self.peek(0), None | Some('|' | ')')) {
            let first = self.at == start;
            let next = self.repeated();
            whole = Part {
                empty: whole.empty && next.empty,
                empty_last: whole.empty_last && next.empty_last,
                lazy: first && next.lazy,
                // Another way of the part before ends where the next one can't
                // begin.
                varies: whole.varies || next.varies || whole.again.meets(next.first),
                first: match whole.empty {
                    true => whole.first.with(next.first),
                    false => whole.first,
                },
                again: match next.empty {
                    true => whole.again.with(next.again),
                    false => next.again,
                },
                conditional: whole.conditional || next.conditional,
                size: whole.size.saturating_add(next.size),
            };
        }
        whole.empty_last |= !whole.empty;
        whole
    }

    /// An atom with its quantifier.
    fn repeated(&mut self) -> Part {
        let first = self.opened + 1;
        let before = self.set.clone();
        self.copy();
        let (start, inner) = (self.pieces.len(), self.counting.len());
        let from = self.met.len();
        let atom = self.atom();
        self.copy();
        let place = self.at;
        let Some(quantifier) = self.quantifier() else {
            return match atom {
                Atom::Part(part) | Atom::Condition(part) => part,
                Atom::Later => NOTHING,
            };
        };
        let Quantifier { least, most, lazy } = quantifier;
        self.meet_quantifier(from, place, &quantifier);
        if self.is_count_at_group(self.at) {
            self.shape.only_accepted_there = Some(COUNT_AT_GROUP);
        }
        let part = match atom {
            Atom::Part(part) => part,
            Atom::Condition(_) if self.is_count_at_group(place) => {
                self.shape.only_accepted_there = Some(COUNT_AT_GROUP);
                return NOTHING;
            }
            Atom::Condition(_) => {
                self.reject("a quantifier for a condition such as \\b or (?=a)");
                return NOTHING;
            }
            Atom::Later => {
                self.unlike(LATER);
                return NOTHING;
            }
        };
        if part.lazy && !lazy && most.is_none() && least < 2 {
            self.unlike(LAZY);
        }
        let varies = most != Some(least);
        if most != Some(0) && most != Some(1) {
            self.nested.extend(self.counting.drain(inner..));
        }
        let has_groups = first <= self.opened;
        if part.empty && has_groups && least > 0 && most != Some(1) {
            let counts = least > 1 || most.is_some();
            if counts || part.size > MOST_SIMPLE {
                self.unlike(EMPTY_GROUP);
            }
        }
        if part.empty && least > 1 && (part.conditional || !part.empty_last) {
            // An empty round ends the repetition in Nashorn. In ECMAScript another
            // one follows, which can match something.
            self.unlike(EMPTY_COUNTED);
        }
        if part.has_other_ways() && ((least, most) != (0, None) || part.empty) {
            self.counting.push(place);
        }
        if self.rewrite.contains(&place) {
            if part.empty && (has_groups || most != Some(1)) {
                self.unlike(NESTED);
            }
            self.write_loop(start, &quantifier, has_groups);
        }
        if part.empty && !part.empty_last && !lazy && varies {
            self.unlike(EMPTY_FIRST);
        }
        let groups = (first..self.opened + 1).filter(|group| !self.lost.contains(group));
        let groups: Vec<_> = groups.collect();
        if most != Some(0) && most != Some(1) {
            let seldom = groups.iter().filter(|group| !self.set.contains(group));
            self.shape.kept.extend(seldom);
        }
        if part.empty && varies {
            // The groups that a round without a text can set. If there is no limit,
            // Nashorn only keeps those of a condition.
            let new = groups.into_iter().filter(|group| {
                self.ahead.contains(group) || most.is_some() && self.empty.contains(group)
            });
            let new: Vec<_> = new.collect();
            match most {
                Some(0 | 1) => self.shape.kept.extend(new),
                Some(_) => self.shape.renewed |= !new.is_empty(),
                None => self.shape.renewed |= least == 0 && !lazy && !new.is_empty(),
            }
        }
        if least == 0 {
            self.set = before;
        }
        if (least, most) == (1, Some(1)) {
            return part;
        }
        let rounds = match most {
            Some(most) => most.max(least),
            None => least.max(1),
        };
        Part {
            empty: least == 0 || part.empty,
            empty_last: !lazy && part.empty_last,
            lazy: lazy && least == 1 && most.is_none(),
            varies: part.varies
                || most != Some(1) && part.again.meets(part.first)
                || varies && (lazy || part.empty),
            first: part.first,
            // With fewer rounds, it ends where another round has begun.
            again: match varies {
                true => part.again.with(part.first),
                false => part.again,
            },
            conditional: part.conditional,
            size: part.size.saturating_mul(rounds).saturating_add(1),
        }
    }

    /// Note a quantifier for the elements from this one on.
    fn meet_quantifier(&mut self, from: usize, place: usize, quantifier: &Quantifier) {
        let braces = self.text[place] == u16::from(b'{');
        let Quantifier { least, most, lazy } = *quantifier;
        self.mark(from, if braces { COUNTED } else { LOOP });
        if self.met[from..]
            .iter()
            .any(|met| met.0 == Element::Reference)
        {
            // In the next round everything is behind it.
            self.mark(from, self.behind);
        }
        self.meet(match (braces, most) {
            _ if least.max(most.unwrap_or(0)) > MOST_ROUNDS => Element::LargeCount,
            (true, _) => Element::Count,
            (false, Some(_)) => Element::Optional,
            (false, None) => Element::Loop,
        });
        if lazy {
            self.meet(Element::Lazy);
        }
    }

    /// Write the loop over the pieces from `start` so that the engine doesn't
    /// need the number of its rounds.
    fn write_loop(&mut self, start: usize, quantifier: &Quantifier, has_groups: bool) {
        self.copied = self.at;
        let Quantifier { least, most, lazy } = *quantifier;
        let (before, after) = match (least, most) {
            (1, Some(1)) => return,
            (0, Some(1)) if lazy => ("(?:|", ")"),
            (0, Some(1)) => ("(?:", "|)"),
            (1, None) if !has_groups => {
                self.pieces.extend_from_within(start..);
                ("", if lazy { "*?" } else { "*" })
            }
            _ => return self.unlike(NESTED),
        };
        self.pieces.insert(start, Piece::Other(before));
        self.pieces.push(Piece::Other(after));
        if self.pieces.len() > MOST_PIECES {
            self.unlike(NESTED);
        }
    }

    /// Whether there is a count in braces, and a group begins right behind it.
    fn is_count_at_group(&mut self, place: usize) -> bool {
        let at = std::mem::replace(&mut self.at, place);
        let is_count = self.peek(0) == Some('{') && self.quantifier().is_some();
        // A lookahead is a condition, not a group for this rule.
        let found = is_count
            && self.peek(0) == Some('(')
            && (self.peek(1) != Some('?') || self.peek(2) == Some(':'));
        self.at = at;
        found
    }

    fn quantifier(&mut self) -> Option<Quantifier> {
        let (least, most) = match self.peek(0)? {
            '*' => (0, None),
            '+' => (1, None),
            '?' => (0, Some(1)),
            '{' => {
                let length = self.text[self.at..]
                    .iter()
                    .position(|c| *c == u16::from(b'}'))?;
                let inner = &self.text[self.at + 1..self.at + length];
                let inner = String::from_utf16_lossy(inner);
                let number = |digits: &str| {
                    let known = !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit());
                    known.then(|| digits.parse().unwrap_or(usize::MAX))
                };
                let counts = match inner.split_once(',') {
                    None => (number(&inner)?, Some(number(&inner)?)),
                    Some((least, "")) => (number(least)?, None),
                    Some((least, most)) => (number(least)?, Some(number(most)?)),
                };
                self.at += length;
                counts
            }
            _ => return None,
        };
        self.at += 1;
        let lazy = self.skip('?');
        Some(Quantifier { least, most, lazy })
    }

    fn atom(&mut self) -> Atom {
        let (start, unit) = (self.at, self.text[self.at]);
        let c = symbol(unit);
        self.at += 1;
        let (element, part) = match c {
            '(' => return self.parenthesis(),
            '[' => return Atom::Part(Part::one_of(self.class())),
            '^' | '$' => {
                // The engine rejects quantified anchors. Only a count just before
                // a group can make that error catchable here but not in Nashorn.
                if self.is_count_at_group(self.at) {
                    self.shape.only_accepted_there = Some(COUNT_AT_GROUP);
                }
                if c == '^' {
                    self.shape.lines = true;
                    self.starts += 1;
                    (Element::Start, CONDITION)
                } else {
                    (Element::End, CONDITION)
                }
            }
            '\\' => return self.escape(),
            // Everything but line breaks.
            '.' => (Element::Dot, LETTER),
            '{' if self.is_like_a_count() => (Element::OtherCount, LETTER),
            _ => {
                self.meet_symbol(start, unit, plain(unit));
                self.shape.disputed |= is_disputed(c);
                return Atom::Part(Part::one_of(Letters::of(c).in_both_cases()));
            }
        };
        self.meet(element);
        Atom::Part(part)
    }

    /// Whether a brace that begins no count looks like one: with a digit behind it,
    /// or one beyond ASCII before the next brace.
    fn is_like_a_count(&self) -> bool {
        let inner = self.text[self.at..].iter().copied().map(symbol);
        let mut inner = inner.take_while(|c| *c != '}');
        self.peek(0).is_some_and(char::is_numeric) || inner.any(|c| !c.is_ascii() && c.is_numeric())
    }

    fn parenthesis(&mut self) -> Atom {
        let from = self.met.len();
        if !self.skip('?') {
            self.meet(Element::Group);
            self.members.push(0..0);
            self.opened += 1;
            let group = self.opened;
            self.around.push(group);
            let part = self.choice();
            self.close();
            self.mark(from + 1, GROUP);
            self.members[group - 1] = from + 1..self.met.len();
            self.around.pop();
            self.set.insert(group);
            if part.empty {
                self.empty.insert(group);
            }
            return Atom::Part(Part {
                lazy: false,
                size: part.size.saturating_add(1),
                ..part
            });
        }
        let kind = self.peek(0);
        self.at += 1;
        let (first, before) = (self.opened + 1, self.set.clone());
        let starts = self.starts;
        let place = match kind {
            Some(':') => 0,
            Some('=') => AHEAD,
            Some('!') => NOT_AHEAD,
            _ => {
                self.reject("a group that begins with (? and isn't one of ECMAScript 5.1");
                0
            }
        };
        self.meet(match kind {
            Some('=') => Element::Condition,
            Some('!') => Element::NegativeCondition,
            _ => Element::PlainGroup,
        });
        let part = self.choice();
        self.close();
        self.mark(from + 1, place);
        let end = self.opened + 1;
        let condition = Atom::Condition(Part {
            size: part.size.saturating_add(1),
            ..CONDITION
        });
        match kind {
            Some('=') => {
                if first < end {
                    self.shape.ahead.push([first..end, end..end]);
                    self.ahead.extend(first..end);
                }
                condition
            }
            Some('!') => {
                self.set = before;
                self.lost.extend(first..end);
                self.shape.splits_ends |= self.starts > starts;
                condition
            }
            _ => Atom::Part(part),
        }
    }

    fn close(&mut self) {
        if !self.skip(')') {
            self.meet(Element::LoneParenthesis);
        }
    }

    /// What follows a backslash outside of a class.
    fn escape(&mut self) -> Atom {
        let Some(c) = self.peek(0) else {
            self.meet(Element::LastBackslash);
            return Atom::Part(LETTER);
        };
        match c {
            'b' | 'B' => {
                self.shape.boundaries = true;
                self.shape.splits_words |= c == 'b';
                self.starts += usize::from(c == 'B');
                self.at += 1;
                self.replace(self.at - 2, Piece::Boundary { other: c == 'B' });
                self.meet(Element::Boundary);
                Atom::Condition(CONDITION)
            }
            '1'..='9' => self.reference(),
            _ => {
                let symbol = self.symbol_after_backslash();
                Atom::Part(Part::one_of(meaning(c, symbol).in_both_cases()))
            }
        }
    }

    fn reference(&mut self) -> Atom {
        let digits = self.text[self.at..].iter().copied().map(symbol);
        let digits: String = digits.take_while(char::is_ascii_digit).collect();
        let group = digits.parse().unwrap_or(usize::MAX);
        if group > self.groups {
            // A code in octal digits, or the digit itself.
            self.symbol_after_backslash();
            return Atom::Part(LETTER);
        }
        self.at += digits.len();
        if group > self.opened {
            // In ECMAScript it matches the empty text, which is the same as none.
            self.meet(Element::EarlyReference);
            return Atom::Later;
        }
        for (_, places) in &mut self.met[self.members[group - 1].clone()] {
            *places |= REFERENCED;
        }
        self.meet(Element::Reference);
        self.reference = Some(self.at);
        self.behind |= match self.empty.contains(&group) {
            true => BEHIND | BEHIND_EMPTY,
            false => BEHIND,
        };
        if self.lost.contains(&group) {
            return Atom::Later;
        }
        if self.around.contains(&group) {
            self.unlike(ITSELF);
        } else if !self.set.contains(&group) {
            self.unlike(WITHOUT_TEXT);
        }
        Atom::Part(if self.empty.contains(&group) {
            Part {
                first: Letters::ALL,
                ..NOTHING
            }
        } else {
            LETTER
        })
    }

    /// One symbol after a backslash, or none for a class such as `\d`.
    fn symbol_after_backslash(&mut self) -> Option<char> {
        let start = self.at - 1;
        let Some(c) = self.peek(0) else {
            self.meet(Element::LastBackslash);
            return None;
        };
        self.at += 1;
        let next = self.peek(0);
        let (element, code) = match c {
            'd' | 'D' | 'w' | 'W' => (Element::ClassEscape, None),
            's' | 'S' => {
                self.shape.spaces = true;
                (Element::SpaceEscape, None)
            }
            'b' => (Element::ControlEscape, Some(8)),
            't' => (Element::ControlEscape, Some(9)),
            'n' => (Element::ControlEscape, Some(10)),
            'v' => (Element::ControlEscape, Some(11)),
            'f' => (Element::ControlEscape, Some(12)),
            'r' => (Element::ControlEscape, Some(13)),
            'c' => match next.filter(char::is_ascii_alphabetic) {
                Some(letter) => {
                    self.at += 1;
                    (Element::ControlLetter, Some(letter as u16 % 32))
                }
                None => (Element::BrokenControl, Some(c as u16)),
            },
            'x' => match self.digits(2) {
                Some(code) => (Element::Hex, Some(code)),
                None => (Element::BrokenHex, Some(c as u16)),
            },
            'u' if next == Some('{') => (Element::BracedUnicode, Some(c as u16)),
            'u' => match self.digits(4) {
                // The engine looks for the other half in any escape that follows.
                Some(code @ 0xD800..=0xDBFF)
                    if self.peek(0) == Some('\\') && self.peek(1) == Some('u') =>
                {
                    (Element::UnicodePair, Some(code))
                }
                Some(code @ 0xD800..=0xDFFF) => (Element::UnicodeHalf, Some(code)),
                Some(code) => (Element::Unicode, Some(code)),
                None => (Element::BrokenUnicode, Some(c as u16)),
            },
            '0' if next.is_some_and(|next| next.is_ascii_digit()) => (Element::NulDigit, Some(0)),
            '0' => (Element::Nul, Some(0)),
            '1'..='7' => {
                let mut code = c as u16 - u16::from(b'0');
                while let Some(digit) = self.peek(0).and_then(|c| c.to_digit(8)) {
                    if code * 8 + digit as u16 > 0o377 {
                        break;
                    }
                    code = code * 8 + digit as u16;
                    self.at += 1;
                }
                (Element::Octal, Some(code))
            }
            _ => {
                let unit = self.text[self.at - 1];
                let element = match plain(unit) {
                    _ if c.is_ascii_digit() => Element::Octal,
                    _ if c.is_ascii_alphabetic() => Element::EscapedLetter,
                    Element::Ascii | Element::Bracket => Element::EscapedSign,
                    Element::Control | Element::LineBreak => Element::EscapedControl,
                    _ => Element::EscapedBeyond,
                };
                (element, Some(unit))
            }
        };
        self.meet_symbol(start, code.unwrap_or(0), element);
        let symbol = symbol(code?);
        self.shape.disputed |= is_disputed(symbol);
        Some(symbol)
    }

    /// The code in this many hexadecimal digits.
    fn digits(&mut self, count: usize) -> Option<u16> {
        let digits = self.text.get(self.at..self.at + count)?;
        let digits = String::from_utf16_lossy(digits);
        if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return None;
        }
        self.at += count;
        u16::from_str_radix(&digits, 16).ok()
    }

    /// A class, and what it can match.
    fn class(&mut self) -> Letters {
        let from = self.met.len();
        let others = self.skip('^');
        self.meet(match self.peek(0) {
            Some(']') => Element::EmptyClass,
            _ => Element::Class,
        });
        let (mut known, mut letters) = (true, Letters::NONE);
        loop {
            let Some(c) = self.peek(0) else {
                self.meet(Element::OpenClass);
                break;
            };
            if c == ']' {
                self.at += 1;
                break;
            }
            let member = self.met.len();
            let (first, begin) = self.member();
            known &= begin != Letters::ALL;
            letters = letters.with(begin);
            if self.peek(0) != Some('-') || matches!(self.peek(1), None | Some(']')) {
                continue;
            }
            // In Nashorn a range from a class begins with the symbol before it, or
            // with U+0000. The class counts, too.
            let is_class = |(element, _): &(Element, Places)| {
                matches!(element, Element::ClassEscape | Element::SpaceEscape)
            };
            let (first, element) = match first {
                Some(first) => (first, Element::Range),
                None if self.met[from + 1..].iter().all(is_class) => {
                    self.replace(self.at, Piece::Other("\\x00"));
                    self.shape.rewritten = true;
                    ('\0', Element::RangeFromClass)
                }
                None => ('\0', Element::RangeBehindSymbol),
            };
            self.at += 1;
            let (last, end) = self.member();
            self.mark(member, RANGE);
            self.meet(element);
            known &= end != Letters::ALL;
            letters = letters.with(Letters::of(first).with(end).filled());
            match last {
                Some(last) => {
                    self.shape.disputed |= DISPUTED.iter().any(|c| (first..=last).contains(c));
                }
                None => self.reject("a class such as \\d at the end of a range"),
            }
        }
        self.mark(from + 1, CLASS);
        match (known, others) {
            (false, _) => Letters::ALL,
            (true, true) => letters.without(),
            (true, false) => letters.in_both_cases(),
        }
    }

    /// A member of a class: its symbol, unless it is a class such as `\d`, and
    /// what it matches.
    fn member(&mut self) -> (Option<char>, Letters) {
        let (start, unit) = (self.at, self.text[self.at]);
        let c = symbol(unit);
        self.at += 1;
        if c == '\\' {
            let c = self.peek(0);
            let symbol = self.symbol_after_backslash();
            if c == Some('W') {
                self.replace(start, Piece::NotWord);
                self.shape.rewritten = true;
            }
            return (symbol, c.map_or(Letters::ALL, |c| meaning(c, symbol)));
        }
        self.meet_symbol(
            start,
            unit,
            match plain(unit) {
                // They have no other meaning here.
                Element::Bracket => Element::Ascii,
                element => element,
            },
        );
        self.shape.disputed |= is_disputed(c);
        (Some(c), Letters::of(c))
    }
}

/// The element that a code unit is without a backslash.
fn plain(unit: u16) -> Element {
    match symbol(unit) {
        '{' | '}' | ']' => Element::Bracket,
        _ if LINE_BREAKS.contains(&unit) => Element::LineBreak,
        c if c.is_ascii_control() => Element::Control,
        c if c.is_ascii() => Element::Ascii,
        _ if (0xD800..=0xDFFF).contains(&unit) => Element::Half,
        _ => Element::Beyond,
    }
}

/// What `c` matches after a backslash, with the symbol that has been read.
fn meaning(c: char, symbol: Option<char>) -> Letters {
    match c {
        'd' => Letters::DIGITS,
        'D' => Letters::DIGITS.without(),
        'w' => Letters::WORD,
        'W' => Letters::WORD.without(),
        's' => Letters::SPACES,
        'S' => Letters::SPACES.without(),
        // Control symbols, and digits that can be a code.
        'b' | 'c' | 'f' | 'n' | 'r' | 't' | 'v' | '0'..='9' => Letters::ALL,
        _ => symbol.map_or(Letters::ALL, Letters::of),
    }
}

/// Letters with other cases than in Nashorn: for each pair that only the engine
/// takes as the two cases of a letter one of them, and those with the upper case
/// of another small letter, for which Nashorn has several rules.
const DISPUTED: &[char] = &[
    '\u{b5}', '\u{131}', '\u{17f}', '\u{1c5}', '\u{1c8}', '\u{1cb}', '\u{1f2}', '\u{345}',
    '\u{3c2}', '\u{3d0}', '\u{3d1}', '\u{3d5}', '\u{3d6}', '\u{3f0}', '\u{3f1}', '\u{3f4}',
    '\u{3f5}', '\u{1c80}', '\u{1c81}', '\u{1c82}', '\u{1c83}', '\u{1c84}', '\u{1c85}', '\u{1c86}',
    '\u{1c87}', '\u{1c88}', '\u{1c8a}', '\u{1e9b}', '\u{1e9e}', '\u{1fbe}', '\u{1fd3}', '\u{1fe3}',
    '\u{2126}', '\u{212a}', '\u{212b}', '\u{2c5f}', '\u{a7c1}', '\u{a7cb}', '\u{a7cd}', '\u{a7cf}',
    '\u{a7d1}', '\u{a7d3}', '\u{a7d5}', '\u{a7d7}', '\u{a7d9}', '\u{a7db}', '\u{a7dc}', '\u{fb06}',
];

fn is_disputed(c: char) -> bool {
    !c.is_ascii() && DISPUTED.contains(&c)
}

// ----------------------------------------------------------- while a script runs

/// An expression that the script has used.
struct Known {
    shape: Shape,
    /// What is run in its place, for each set of flags, and with the boundaries
    /// of the engine or those of Nashorn.
    others: RefCell<HashMap<(String, bool), JsRegExp>>,
}

/// The expressions that the script has used.
#[derive(Default)]
struct Expressions(HashMap<JsString, Rc<Known>>);
const MOST_EXPRESSIONS: usize = 1000;

/// While this is present, nothing reads the groups of a match.
struct Ungrouped;

/// While this is present, an expression with the flag `g` replaces its matches.
struct Replacing {
    expression: JsObject,
    /// For each match the place behind its end if it is empty, and otherwise
    /// nothing.
    ends: RefCell<Vec<Option<usize>>>,
    /// The engine first finds all matches. Later ones belong to the function
    /// that gives the new texts.
    complete: Cell<bool>,
    /// The number of matches that have a new text.
    replaced: Cell<usize>,
}

/// Give the text of an expression as it was written, like Nashorn. The engine
/// puts a backslash before each slash, also if there is one, and shows a line
/// break as `\n`. A text with a real line break can only come from `RegExp`, so
/// this function leaves the text with the new object.
pub(super) fn install_source(context: &mut Context) -> JsResult<()> {
    let written = JsSymbol::new(Some(js_string!("written")));
    let written = written.ok_or_else(|| type_error("Too many symbols"))?;
    let expressions = at("RegExp.prototype", context)?;
    let source = js_string!("source");
    let describe = function_of(&at("Object", context)?, "getOwnPropertyDescriptor", context)?;
    let values = [expressions.clone().into(), source.clone().into()];
    let known = describe.call(&JsValue::undefined(), &values, context)?;
    let inner = function_of(&known.to_object(context)?, "get", context)?;
    let get = NativeFunction::from_copy_closure_with_captures(
        |this, _, (inner, written): &(JsFunction, JsSymbol), context| {
            let text = inner.call(this, &[], context)?.to_string(context)?;
            if text.iter().all(|unit| unit != u16::from(b'\\')) {
                return Ok(text.into());
            }
            match this.to_object(context)?.get(written.clone(), context)? {
                known if known.is_string() => Ok(known),
                _ => Ok(without_escapes(&text).into()),
            }
        },
        (inner, written.clone()),
    );
    let get = PropertyDescriptor::builder().get(get.to_js_function(context.realm()));
    expressions.insert_property(source, get.enumerable(false).configurable(true));

    let inner = function_of(&context.global_object(), "RegExp", context)?;
    let class = |make: Make| {
        let captured = (inner.clone(), written.clone());
        let make = NativeFunction::from_copy_closure_with_captures(make, captured);
        FunctionObjectBuilder::new(context.realm(), make)
            .name("RegExp")
            .length(2)
            .constructor(true)
            .build()
    };
    let (class, copies) = (class(make), class(copy));
    let fixed = PropertyDescriptor::builder()
        .value(expressions.clone())
        .writable(false)
        .enumerable(false)
        .configurable(false);
    class.insert_property(js_string!("prototype"), fixed.clone());
    copies.insert_property(js_string!("prototype"), fixed);
    // `split` makes its copy of an expression with this one.
    class.insert_property(JsSymbol::species(), hidden(copies.into()));
    // The engine itself asks for `flags` and `sticky`.
    for newer in ["unicode", "unicodeSets", "dotAll", "hasIndices"] {
        expressions.delete_property_or_throw(JsString::from(newer), context)?;
    }
    let compile = NativeFunction::from_fn_ptr(|_, _, _| Err(stop_unavailable("RegExp.compile")));
    let compile = FunctionObjectBuilder::new(context.realm(), compile)
        .name("compile")
        .length(2)
        .build();
    expressions.insert_property(js_string!("compile"), hidden(compile.into()));
    expressions.insert_property(js_string!("constructor"), hidden(class.clone().into()));
    let global = context.global_object();
    global.insert_property(js_string!("RegExp"), hidden(class.into()));
    Ok(())
}

type Make = fn(&JsValue, &[JsValue], &(JsFunction, JsSymbol), &mut Context) -> JsResult<JsValue>;

fn as_expression(value: &JsValue) -> Option<JsObject> {
    let object = value.as_object();
    object.filter(|object| JsRegExp::from_object(object.clone()).is_ok())
}

/// `RegExp(pattern, flags)` and `new RegExp(pattern, flags)`, sections 15.10.3
/// and 15.10.4 of ECMAScript 5.1. With an expression, Nashorn gives the same
/// object in both cases.
fn make(
    target: &JsValue,
    values: &[JsValue],
    inner: &(JsFunction, JsSymbol),
    context: &mut Context,
) -> JsResult<JsValue> {
    let (pattern, flags) = (argument(values, 0), argument(values, 1));
    if let Some(same) = as_expression(&pattern) {
        return match flags.is_undefined() {
            true => Ok(same.into()),
            false => Err(type_error("Flags for an expression that has its own")),
        };
    }
    let text = match pattern.is_undefined() {
        true => pattern,
        false => pattern.to_string(context)?.into(),
    };
    let flags = match flags.is_undefined() {
        true => js_string!(""),
        false => flags.to_string(context)?,
    };
    let letters = flags.to_std_string_lossy();
    let known = |(place, flag)| "gim".contains(flag) && !letters[..place].contains(flag);
    if !letters.char_indices().all(known) {
        let message = format!("Unknown or repeated flags of an expression: {letters}");
        return Err(JsNativeError::syntax().with_message(message).into());
    }
    copy(target, &[text, flags.into()], inner, context)
}

/// Make an expression from a text or from another expression.
fn copy(
    target: &JsValue,
    values: &[JsValue],
    (inner, written): &(JsFunction, JsSymbol),
    context: &mut Context,
) -> JsResult<JsValue> {
    let text = match as_expression(&argument(values, 0)) {
        Some(other) => other.get(written.clone(), context)?,
        None => argument(values, 0),
    };
    let new = inner.construct(values, target.as_object().as_ref(), context);
    if let (Err(_), Some(text)) = (&new, text.as_string()) {
        let units: Vec<_> = text.iter().collect();
        if let Some(reason) = Shape::of(&units).only_accepted_there {
            return Err(unlike(&text, reason));
        }
    }
    let new = new?;
    if let Some(text) = text.as_string() {
        if text.iter().any(|unit| LINE_BREAKS.contains(&unit)) {
            new.insert_property(written.clone(), hidden(text.into()));
        }
    }
    Ok(new.into())
}

/// Drop the symbol before each slash.
fn without_escapes(text: &JsString) -> JsString {
    let mut units = Vec::with_capacity(text.len());
    for unit in text.iter() {
        if unit == u16::from(b'/') {
            units.pop();
        }
        units.push(unit);
    }
    JsString::from(&units[..])
}

/// Put the rules of Nashorn around the functions that match an expression.
pub(super) fn install(context: &mut Context) -> JsResult<()> {
    let expressions = at("RegExp.prototype", context)?;
    wrap(&expressions, "exec", execute, context)?;
    wrap(
        &expressions,
        "test",
        |this, values, test, context| ungrouped(true, this, values, test, context),
        context,
    )?;
    let texts = at("String.prototype", context)?;
    wrap(&texts, "search", search, context)?;
    wrap(
        &texts,
        "match",
        |this, values, find, context| {
            let global = global(&argument(values, 0), context)?.is_some();
            ungrouped(global, this, values, find, context)
        },
        context,
    )?;
    wrap(&texts, "replace", replace, context)?;
    wrap(&texts, "split", split, context)
}

/// Run a function that doesn't read the groups of its matches, if `sure`. An
/// object with a `toString` of its own runs code of the script, which can read
/// the groups of other matches.
fn ungrouped(
    sure: bool,
    this: &JsValue,
    values: &[JsValue],
    function: &JsFunction,
    context: &mut Context,
) -> JsResult<JsValue> {
    let runs_nothing = |value: &JsValue| match value.as_object() {
        Some(object) => JsRegExp::from_object(object).is_ok(),
        None => true,
    };
    let sure = sure && runs_nothing(this) && values.iter().all(runs_nothing);
    if !sure || uses(context).last_match || context.has_data::<Ungrouped>() {
        return function.call(this, values, context);
    }
    context.insert_data(Ungrouped);
    let result = function.call(this, values, context);
    context.remove_data::<Ungrouped>();
    result
}

/// A value that is an expression with the flag `g`.
fn global(value: &JsValue, context: &mut Context) -> JsResult<Option<JsObject>> {
    let Some(expression) = value.as_object() else {
        return Ok(None);
    };
    if JsRegExp::from_object(expression.clone()).is_err() {
        return Ok(None);
    }
    let global = expression.get(js_string!("global"), context)?;
    Ok(global.to_boolean().then_some(expression))
}

/// With the flag `g`, Nashorn searches like `exec`: from `lastIndex` on, which
/// then is the end of the match. The engine always searches from 0.
fn search(
    this: &JsValue,
    values: &[JsValue],
    search: &JsFunction,
    context: &mut Context,
) -> JsResult<JsValue> {
    let expression = match this.is_null_or_undefined() {
        true => None,
        false => global(&argument(values, 0), context)?,
    };
    let Some(expression) = expression else {
        return ungrouped(true, this, values, search, context);
    };
    let text = [this.to_string(context)?.into()];
    let find = function_of(&expression, "exec", context)?;
    let found = ungrouped(true, &expression.into(), &text, &find, context)?;
    match found.as_object() {
        Some(found) => found.get(js_string!("index"), context),
        None => Ok((-1).into()),
    }
}

/// With the flag `g`, Nashorn puts `lastIndex` behind each empty match after its
/// new text. In the engine it stays 0.
fn replace(
    this: &JsValue,
    values: &[JsValue],
    replace: &JsFunction,
    context: &mut Context,
) -> JsResult<JsValue> {
    let new = argument(values, 1);
    let fixed = new
        .as_string()
        .is_some_and(|text| text.iter().all(|unit| unit != u16::from(b'$')));
    let Some(expression) = global(&argument(values, 0), context)? else {
        return ungrouped(fixed, this, values, replace, context);
    };
    let function = new.as_function();
    let has_function = function.is_some();
    let new = function.map_or(new, |function| moving(function, context).into());
    let values = [expression.clone().into(), new];
    let outer = context.insert_data(Replacing {
        expression: expression.clone(),
        ends: RefCell::default(),
        complete: Cell::default(),
        replaced: Cell::default(),
    });
    let result = ungrouped(fixed, this, &values, replace, context);
    let ended = context.remove_data::<Replacing>();
    if let Some(outer) = outer {
        context.insert_data(*outer);
    }
    let result = result?;
    let last = ended.and_then(|ended| ended.ends.take().into_iter().flatten().last());
    if let Some(last) = last.filter(|_| !has_function) {
        expression.set(js_string!("lastIndex"), last, true, context)?;
    }
    Ok(result)
}

/// A function for new texts that moves `lastIndex` after each of them.
fn moving(function: JsFunction, context: &mut Context) -> JsFunction {
    let moving = NativeFunction::from_copy_closure_with_captures(
        |this, values, function: &JsFunction, context| {
            let text = function.call(this, values, context)?.to_string(context)?;
            if let Some(replacing) = context.get_data::<Replacing>() {
                let number = replacing.replaced.get();
                replacing.replaced.set(number + 1);
                let end = replacing.ends.borrow().get(number).copied().flatten();
                let expression = replacing.expression.clone();
                if let Some(end) = end {
                    expression.set(js_string!("lastIndex"), end, true, context)?;
                }
            }
            Ok(text.into())
        },
        function,
    );
    moving.to_js_function(context.realm())
}

/// Note a match, or that there is no other one, for `replace`.
fn note(expression: &JsObject, found: &JsValue, context: &mut Context) -> JsResult<()> {
    let noted = context.get_data::<Replacing>().is_some_and(|replacing| {
        !replacing.complete.get() && JsObject::equals(&replacing.expression, expression)
    });
    if !noted {
        return Ok(());
    }
    let mut end = None;
    if let Some(found) = found.as_object() {
        if found.get(0, context)?.to_string(context)?.is_empty() {
            let start = found.get(js_string!("index"), context)?;
            end = Some(start.to_length(context)? as usize + 1);
        }
    }
    if let Some(replacing) = context.get_data::<Replacing>() {
        if found.is_null() {
            replacing.complete.set(true);
        } else {
            replacing.ends.borrow_mut().push(end);
        }
    }
    Ok(())
}

/// Whether Nashorn finds nothing because `lastIndex` is negative, which is the
/// same as 0 in the engine.
fn starts_before_text(expression: &JsObject, context: &mut Context) -> JsResult<bool> {
    let last = js_string!("lastIndex");
    let start = expression.get(last.clone(), context)?;
    // The function that gives the value of an object must run only once.
    let before = !start.is_object() && start.to_number(context)? <= -1.0;
    if !before || global(&expression.clone().into(), context)?.is_none() {
        return Ok(false);
    }
    expression.set(last, 0, true, context)?;
    Ok(true)
}

/// `RegExp.prototype.exec`, which every match goes through.
fn execute(
    this: &JsValue,
    values: &[JsValue],
    execute: &JsFunction,
    context: &mut Context,
) -> JsResult<JsValue> {
    let Some((expression, source, known)) = known(this, context)? else {
        return execute.call(this, values, context);
    };
    let shape = &known.shape;
    let reason = shape.rejected.or(shape.only_accepted_there);
    if let Some(reason) = reason.or(shape.unlike) {
        return Err(unlike(&source, reason));
    }
    for (flag, reason) in [
        (js_string!("ignoreCase"), shape.unlike_in_any_case),
        (js_string!("multiline"), shape.unlike_in_lines),
    ] {
        if let Some(reason) = reason {
            if expression.get(flag, context)?.to_boolean() {
                return Err(unlike(&source, reason));
            }
        }
    }
    let text = argument(values, 0).to_string(context)?;
    if starts_before_text(&expression, context)? {
        return Ok(JsValue::null());
    }
    let values = [text.clone().into()];
    let end = text.iter().last();
    if shape.lines && end.is_some_and(|end| LINE_BREAKS.contains(&end)) {
        let lines = expression.get(js_string!("multiline"), context)?;
        if lines.to_boolean() {
            return Err(unlike(&source, LINE));
        }
    }
    let mut wide = false;
    if text.iter().any(|unit| !symbol(unit).is_ascii()) || shape.disputed {
        if shape.spaces && text.iter().any(|unit| unit == 0x180E) {
            return Err(unlike(&source, SPACE));
        }
        if (shape.disputed || text.iter().any(|unit| is_disputed(symbol(unit))))
            && expression
                .get(js_string!("ignoreCase"), context)?
                .to_boolean()
        {
            return Err(unlike(&source, CASE));
        }
        wide = shape.boundaries && text.iter().any(is_wide_word);
    }
    let found = if wide || shape.rewritten {
        let other = known.other(&expression, &source, wide, context)?;
        let last = js_string!("lastIndex");
        let start = expression.get(last.clone(), context)?;
        other.set(last.clone(), start, true, context)?;
        let found = execute.call(&other.clone().into(), &values, context)?;
        let end = other.get(last.clone(), context)?;
        expression.set(last, end, true, context)?;
        found
    } else {
        execute.call(this, &values, context)?
    };
    note(&expression, &found, context)?;
    if let Some(groups) = found.as_object() {
        if !context.has_data::<Ungrouped>() && shape.has_other_groups() {
            let length = groups.get(js_string!("length"), context)?;
            let mut has_text = Vec::new();
            for group in 0..length.to_length(context)? {
                has_text.push(!groups.get(group, context)?.is_undefined());
            }
            if shape.other_groups(|group| has_text.get(group).copied().unwrap_or_default()) {
                return Err(unlike(&source, GROUPS));
            }
        }
    }
    Ok(found)
}

/// Nashorn adds an empty text if the separator matches at the end of the text
/// but wouldn't match the empty text alone, as `\b` after the last word.
fn split(
    this: &JsValue,
    values: &[JsValue],
    split: &JsFunction,
    context: &mut Context,
) -> JsResult<JsValue> {
    if let Some((_, source, known)) = known(&argument(values, 0), context)? {
        let shape = &known.shape;
        if shape.empty && uses(context).last_match {
            return Err(unlike(&source, LAST_MATCH));
        }
        if shape.splits_words || shape.splits_ends {
            let last = this.to_string(context)?.iter().last();
            if last.is_some_and(|last| shape.splits_ends || is_word(last)) {
                return Err(unlike(&source, SPLIT));
            }
        }
    }
    split.call(this, values, context)
}

/// The expression that a value is, with its text.
fn known(
    value: &JsValue,
    context: &mut Context,
) -> JsResult<Option<(JsObject, JsString, Rc<Known>)>> {
    let Some(expression) = value.as_object() else {
        return Ok(None);
    };
    if JsRegExp::from_object(expression.clone()).is_err() {
        return Ok(None);
    }
    let source = expression.get(js_string!("source"), context)?;
    let source = source.to_string(context)?;
    let known = context
        .get_data::<Expressions>()
        .and_then(|expressions| expressions.0.get(&source));
    if let Some(known) = known {
        return Ok(Some((expression, source, Rc::clone(known))));
    }
    let text: Vec<_> = source.iter().collect();
    let new = Rc::new(Known {
        shape: Shape::of(&text),
        others: RefCell::default(),
    });
    let mut expressions = context.remove_data::<Expressions>().unwrap_or_default();
    if expressions.0.len() >= MOST_EXPRESSIONS {
        expressions.0.clear();
    }
    expressions.0.insert(source.clone(), Rc::clone(&new));
    context.insert_data(*expressions);
    Ok(Some((expression, source, new)))
}

impl Known {
    /// The expression that is run in place of this one. `wide` has `\b` and
    /// `\B` as Nashorn understands them.
    fn other(
        &self,
        expression: &JsObject,
        source: &JsString,
        wide: bool,
        context: &mut Context,
    ) -> JsResult<JsRegExp> {
        let flags = JsRegExp::from_object(expression.clone())?.flags(context)?;
        let key = (flags, wide);
        if let Some(other) = self.others.borrow().get(&key) {
            return Ok(other.clone());
        }
        let units: Vec<_> = source.iter().collect();
        let mut text = Vec::new();
        for piece in &self.shape.pieces {
            match piece {
                Piece::Same(range) => text.extend_from_slice(&units[range.clone()]),
                Piece::Other(other) => text.extend(other.encode_utf16()),
                Piece::NotWord if key.0.contains('i') => text.extend(NOT_WORD.encode_utf16()),
                Piece::NotWord => text.extend(r"\W".encode_utf16()),
                Piece::Boundary { other } => {
                    let boundary = match (wide, other) {
                        (true, other) => &WIDE_BOUNDARIES[usize::from(*other)],
                        (false, false) => r"\b",
                        (false, true) => r"\B",
                    };
                    text.extend(boundary.encode_utf16());
                }
            }
        }
        let flags = JsString::from(key.0.as_str());
        let other = JsRegExp::new(JsString::from(&text[..]), flags, context);
        let other = other.map_err(|_| unlike(source, NESTED))?;
        self.others.borrow_mut().insert(key, other.clone());
        Ok(other)
    }
}

/// The code units that belong to a word for `\b` in Nashorn: letters, marks,
/// decimal digits and connectors.
static WORD: LazyLock<Vec<RangeInclusive<u16>>> = LazyLock::new(|| {
    let plane: String = ('\0'..='\u{ffff}').collect();
    let word = Pattern::compile(r"[\p{L}\p{M}\p{Nd}\p{Pc}]+");
    let runs = word.and_then(|word| word.find_all(&plane));
    let runs = runs.unwrap_or_default().into_iter().flatten().flatten();
    // The text lacks the surrogates.
    let unit = |place: usize| (place + if place < 0xD800 { 0 } else { 0x800 }) as u16;
    runs.map(|(start, end)| unit(start)..=unit(end - 1))
        .collect()
});

/// `\b` and `\B` for these words.
static WIDE_BOUNDARIES: LazyLock<[String; 2]> = LazyLock::new(|| {
    let mut word = String::new();
    for range in WORD.iter() {
        let _ = write!(word, "\\u{:04x}-\\u{:04x}", range.start(), range.end());
    }
    [
        format!("(?:(?<=[{word}])(?![{word}])|(?<![{word}])(?=[{word}]))"),
        format!("(?:(?<=[{word}])(?=[{word}])|(?<![{word}])(?![{word}]))"),
    ]
});

/// The ends of lines for `^` and `$`.
const LINE_BREAKS: [u16; 4] = [0x0A, 0x0D, 0x2028, 0x2029];

/// A code unit as a character. Half of a surrogate pair is none.
fn symbol(unit: u16) -> char {
    char::from_u32(unit.into()).unwrap_or(char::REPLACEMENT_CHARACTER)
}

fn is_word(unit: u16) -> bool {
    let next = WORD.partition_point(|range| *range.end() < unit);
    WORD.get(next).is_some_and(|range| range.contains(&unit))
}

fn is_wide_word(unit: u16) -> bool {
    unit > 0x7F && is_word(unit)
}

/// End the script. It must not get another result than in Nashorn.
fn unlike(source: &JsString, reason: &str) -> JsError {
    let source = source.to_std_string_lossy();
    stop_unavailable(&format!(
        "The regular expression /{source}/, with {reason},"
    ))
}
