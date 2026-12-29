//! The forms of regular expressions that run.
//!
//! The script engine follows a newer standard than Nashorn, and both have corners
//! of their own. So an expression runs only if each of its elements has a row in
//! [`FORMS`] that allows the places where the element is. All rows were compared
//! with Picard, element by element and place by place. Anything else ends the
//! script with the name of the element, also what nobody has thought of.
//!
//! [`super::regexp`] reads the elements. It also has the rules for those that
//! depend on each other, such as loops inside of loops.

/// Something that an expression is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Element {
    /// A symbol of ASCII without a meaning of its own.
    Ascii,
    /// `{`, `}` or `]` without a meaning of its own.
    Bracket,
    Control,
    LineBreak,
    /// A symbol beyond ASCII up to U+FFFF.
    Beyond,
    /// A symbol above U+FFFF.
    Pair,
    /// Half of a surrogate pair.
    Half,

    /// `\d`, `\D`, `\w` or `\W`
    ClassEscape,
    /// `\s` or `\S`
    SpaceEscape,
    /// `\f`, `\n`, `\r`, `\t` or `\v`
    ControlEscape,
    /// `\cA`
    ControlLetter,
    /// `\x41`
    Hex,
    /// `\u0041`
    Unicode,
    /// `\ud83d`
    UnicodeHalf,
    /// `\ud83d\ude00`, also if one of them is no escape, and `\ud83d` before any
    /// other `\u`
    UnicodePair,
    /// `\0`
    Nul,
    /// `\0` and a digit
    NulDigit,
    /// `\1` without such a group
    Octal,
    /// `\.`
    EscapedSign,
    /// `\a`
    EscapedLetter,
    EscapedControl,
    EscapedBeyond,
    /// `\x` without two digits
    BrokenHex,
    /// `\u` without four digits
    BrokenUnicode,
    /// `\u{`
    BracedUnicode,
    /// `\c` without a letter
    BrokenControl,
    LastBackslash,

    Dot,
    Class,
    /// `[]` or `[^]`
    EmptyClass,
    /// `[` without an end
    OpenClass,
    Range,
    /// `[\w-a]`
    RangeFromClass,
    /// `[a\w-z]`
    RangeBehindSymbol,

    Group,
    /// `(?:a)`
    PlainGroup,
    Choice,
    /// `(?=a)`
    Condition,
    /// `(?!a)`
    NegativeCondition,
    /// A parenthesis without the other one
    LoneParenthesis,
    /// `(a)\1`
    Reference,
    /// `\1(a)`
    EarlyReference,
    /// `\1\9`, or a digit beyond ASCII behind `\1`
    MoreDigits,

    Start,
    End,
    /// `\b` or `\B`
    Boundary,

    /// `*`, `+` or `{1,}`
    Loop,
    /// `?`
    Optional,
    /// `{2}` or `{1,2}`
    Count,
    /// `{100001}`
    LargeCount,
    /// `{1a}`, or digits beyond ASCII between braces
    OtherCount,
    /// `+?` and its like
    Lazy,
}

impl Element {
    /// The name in a message.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Ascii => "an ASCII symbol",
            Self::Bracket => "a bracket or brace without the other one",
            Self::Control => "a control symbol",
            Self::LineBreak => "a line break",
            Self::Beyond => "a symbol beyond ASCII",
            Self::Pair => "a symbol above U+FFFF",
            Self::Half => "half of a surrogate pair",
            Self::ClassEscape => "\\d, \\D, \\w or \\W",
            Self::SpaceEscape => "\\s or \\S",
            Self::ControlEscape => "an escape such as \\n",
            Self::ControlLetter => "an escape such as \\cA",
            Self::Hex => "an escape such as \\x41",
            Self::Unicode => "an escape such as \\u0041",
            Self::UnicodeHalf => "an escape for half of a surrogate pair",
            Self::UnicodePair => "an escape for half of a surrogate pair beside another one",
            Self::Nul => "\\0",
            Self::NulDigit => "a digit after \\0",
            Self::Octal => "a code in octal digits, or a reference to a group that isn't there",
            Self::EscapedSign => "a backslash before a sign",
            Self::EscapedLetter => "a backslash before a letter that has no meaning with it",
            Self::EscapedControl => "a backslash before a control symbol",
            Self::EscapedBeyond => "a backslash before a symbol beyond ASCII",
            Self::BrokenHex => "\\x without two digits",
            Self::BrokenUnicode => "\\u without four digits",
            Self::BracedUnicode => "\\u and a brace",
            Self::BrokenControl => "\\c without a letter",
            Self::LastBackslash => "a backslash at the end",
            Self::Dot => "a dot",
            Self::Class => "a class",
            Self::EmptyClass => "an empty class",
            Self::OpenClass => "a class without an end",
            Self::Range => "a range",
            Self::RangeFromClass => "a range that begins with a class such as \\w",
            Self::RangeBehindSymbol => "a range that begins with a class behind a symbol",
            Self::Group => "a group",
            Self::PlainGroup => "a group such as (?:a)",
            Self::Choice => "alternatives",
            Self::Condition => "a condition such as (?=a)",
            Self::NegativeCondition => "a condition such as (?!a)",
            Self::LoneParenthesis => "a parenthesis without the other one",
            Self::Reference => "a reference to a group",
            Self::EarlyReference => "a reference to a later group",
            Self::MoreDigits => "\\8, \\9 or a digit beyond ASCII right behind a reference",
            Self::Start => "^",
            Self::End => "$",
            Self::Boundary => "\\b or \\B",
            Self::Loop => "a repeated part",
            Self::Optional => "an optional part",
            Self::Count => "a count",
            Self::LargeCount => "a count above 100000",
            Self::OtherCount => "digits behind a brace that are no count",
            Self::Lazy => "a lazy quantifier",
        }
    }
}

/// Where an element is. Several places can come together.
pub(super) type Places = u16;

/// In a class.
pub(super) const CLASS: Places = 1;
/// At an end of a range.
pub(super) const RANGE: Places = 1 << 1;
/// In a part with `*`, `+`, `?` or their lazy forms.
pub(super) const LOOP: Places = 1 << 2;
/// In a part with a count.
pub(super) const COUNTED: Places = 1 << 3;
/// In a group.
pub(super) const GROUP: Places = 1 << 4;
/// In a condition `(?=...)`.
pub(super) const AHEAD: Places = 1 << 5;
/// In a condition `(?!...)`.
pub(super) const NOT_AHEAD: Places = 1 << 6;
/// In a group that a reference repeats.
pub(super) const REFERENCED: Places = 1 << 7;
/// Behind a reference.
pub(super) const BEHIND: Places = 1 << 8;
/// Behind a reference that can match the empty text.
pub(super) const BEHIND_EMPTY: Places = 1 << 9;
/// In an expression with the flag `i`.
pub(super) const ANY_CASE: Places = 1 << 10;
/// In an expression with the flag `m`.
pub(super) const LINES: Places = 1 << 11;

/// Everywhere outside of a class.
const OUTSIDE: Places = LOOP
    | COUNTED
    | GROUP
    | AHEAD
    | NOT_AHEAD
    | REFERENCED
    | BEHIND
    | BEHIND_EMPTY
    | ANY_CASE
    | LINES;
/// Outside, or in a class that is anywhere.
const INSIDE: Places = CLASS | OUTSIDE;
/// Also at an end of a range.
const EVERYWHERE: Places = RANGE | INSIDE;

/// The elements that run, the places where they do, and the questions to Picard
/// that show it. Those of the list `places` have each element in each place.
///
/// What isn't here ends the script. That is so for `\u{61}`, half of a pair as an
/// escape beside another half, `[a\w-z]`, a digit after `\0`, `\9` or a digit
/// beyond ASCII behind a reference, other digits between braces, counts above
/// 100000, and all that Nashorn rejects itself.
#[rustfmt::skip]
const FORMS: &[(Element, Places)] = &[
    (Element::Ascii, EVERYWHERE), // places, pairs
    (Element::Bracket, OUTSIDE), // places, pairs, all
    (Element::Control, EVERYWHERE), // places, all
    (Element::LineBreak, EVERYWHERE), // places, source
    (Element::Beyond, EVERYWHERE), // places, cases, pairs of letters
    (Element::Pair, INSIDE), // places, pairs
    (Element::Half, INSIDE), // places, pairs

    (Element::ClassEscape, EVERYWHERE), // places, pairs, members, sets
    (Element::SpaceEscape, EVERYWHERE), // places, pairs, members, sets
    (Element::ControlEscape, EVERYWHERE), // places, all
    (Element::ControlLetter, EVERYWHERE), // places, all
    (Element::Hex, EVERYWHERE), // places, all
    (Element::Unicode, EVERYWHERE), // places, all
    (Element::UnicodeHalf, EVERYWHERE), // places, pairs
    (Element::Nul, EVERYWHERE), // places, all
    (Element::Octal, EVERYWHERE), // places, all
    (Element::EscapedSign, EVERYWHERE), // places, all
    (Element::EscapedLetter, INSIDE), // places, all
    (Element::EscapedControl, INSIDE), // places, all
    (Element::EscapedBeyond, INSIDE), // places, all
    (Element::BrokenHex, INSIDE), // places, all
    (Element::BrokenUnicode, INSIDE), // places, all
    (Element::BrokenControl, INSIDE), // places, all

    (Element::Dot, OUTSIDE), // places, pairs
    (Element::Class, OUTSIDE), // places, pairs
    (Element::EmptyClass, OUTSIDE), // places, pairs
    (Element::Range, INSIDE), // places, pairs, cases
    (Element::RangeFromClass, INSIDE), // places, pairs, members, sets

    (Element::Group, OUTSIDE), // places, nested, empty
    (Element::PlainGroup, OUTSIDE), // places, nested
    (Element::Choice, OUTSIDE), // places, nested, unique
    (Element::Condition, OUTSIDE), // places, nested, empty
    (Element::NegativeCondition, OUTSIDE), // places, nested, empty
    (Element::Reference, OUTSIDE), // places, nested, pairs of letters
    (Element::EarlyReference, OUTSIDE), // places, nested, early

    (Element::Start, OUTSIDE), // places, nested
    (Element::End, OUTSIDE), // places, nested
    (Element::Boundary, OUTSIDE & !BEHIND_EMPTY), // places, nested, words

    (Element::Loop, OUTSIDE), // places, nested, unique, rule, loops
    (Element::Optional, OUTSIDE), // places, nested, unique, rule, loops
    (Element::Count, OUTSIDE), // places, nested, unique, loops, counts
    (Element::Lazy, OUTSIDE), // places, nested, rule, loops
];

/// The places where Nashorn and the engine agree, or nothing.
pub(super) fn places_of(element: Element) -> Option<Places> {
    let form = FORMS.iter().find(|(known, _)| *known == element);
    form.map(|(_, places)| *places)
}
