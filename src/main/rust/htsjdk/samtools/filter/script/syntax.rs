//! The syntax tree of a script.
//!
//! Nashorn reads ECMAScript 5.1 with a few additions: `for each (x in y)`,
//! `catch (e if condition)`, `function f(x) x * x`, and function declarations
//! inside of blocks. The parser accepts exactly that language, so a script that
//! Nashorn rejects is an error here as well. The tree keeps the
//! positions in the source, because `source` changes the text and not the tree.

use super::{
    constants::{sort, Sort},
    flow::Flow,
    regexp::Shape,
    source::{unavailable, DEEP},
};
use std::{cell::OnceCell, ops::Range};

/// The reason why a text isn't a script.
#[derive(Debug)]
pub(super) struct SyntaxError {
    pub(super) message: String,
    pub(super) position: usize,
    pub(super) fault: Fault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    /// Nashorn rejects the text too.
    Syntax,
    /// Nashorn can run it, but this implementation can't.
    Unavailable,
    /// The script needs more of the stack than the limit allows.
    Deep,
}

type Parsed<T> = Result<T, SyntaxError>;

// ---------------------------------------------------------------------- tree

/// The value of a literal.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Constant {
    Null,
    Boolean(bool),
    Number(f64),
    /// A number with a point, also `1.0`.
    Fraction(f64),
    Text(String),
}

#[derive(Debug)]
pub(super) struct Expression {
    pub(super) range: Range<usize>,
    pub(super) kind: Kind,
    /// What Nashorn makes of it before the script runs, if it can.
    pub(super) sort: Option<Sort>,
}

impl Expression {
    fn new(range: Range<usize>, kind: Kind) -> Self {
        let sort = sort(&kind);
        Self { range, kind, sort }
    }
}

#[derive(Debug)]
pub(super) enum Kind {
    Constant(Constant),
    Regex {
        /// It means the same in Nashorn and in the engine, for every text.
        plain: bool,
        /// It has the flag `g`.
        global: bool,
    },
    This,
    Name(String),
    /// The elements without the gaps between them.
    Array(Vec<Expression>),
    Object(Vec<Property>),
    Function(Box<Function>),
    /// `object.name`, with the place of the name.
    Member(Box<Expression>, String, Range<usize>),
    /// `object[index]`
    Index(Box<Expression>, Box<Expression>),
    /// A call, with the range between its parentheses.
    Call(Box<Expression>, Vec<Expression>, Range<usize>),
    New(Box<Expression>, Vec<Expression>),
    Unary(&'static str, Box<Expression>),
    /// `++` and `--` on either side.
    Update(Box<Expression>),
    Binary(&'static str, Box<Expression>, Box<Expression>),
    Conditional(Box<[Expression; 3]>),
    Assign(&'static str, Box<Expression>, Box<Expression>),
    Comma(Vec<Expression>),
}

#[derive(Debug)]
pub(super) struct Property {
    pub(super) name: String,
    /// It begins with `get` or `set`.
    pub(super) accessor: bool,
    pub(super) value: Expression,
}

#[derive(Debug)]
pub(super) struct Function {
    pub(super) name: Option<String>,
    /// From the word `function` to the parameters.
    pub(super) head: Range<usize>,
    pub(super) range: Range<usize>,
    pub(super) parameters: Vec<String>,
    pub(super) body: Body,
}

#[derive(Debug)]
pub(super) enum Body {
    Block(Vec<Statement>),
    /// `function f(x) x * x`
    Value(Expression),
}

#[derive(Debug)]
pub(super) struct Statement {
    pub(super) range: Range<usize>,
    pub(super) kind: Action,
    /// Where the statement leads to, once somebody has asked for it.
    pub(super) flow: OnceCell<Flow>,
}

#[derive(Debug)]
pub(super) struct Variable {
    pub(super) name: String,
    pub(super) value: Option<Expression>,
}

/// The first part of a loop head.
#[derive(Debug)]
pub(super) enum Start {
    None,
    Variables(Vec<Variable>),
    Expression(Expression),
}

#[derive(Debug)]
pub(super) struct ForIn {
    /// Whether the loop visits the values instead of the names.
    pub(super) each: bool,
    pub(super) target: Start,
    pub(super) object: Expression,
    pub(super) body: Statement,
}

#[derive(Debug)]
pub(super) struct Catch {
    pub(super) name: String,
    /// The condition after `if`.
    pub(super) guard: Option<Expression>,
    /// From the word `catch` to the block.
    pub(super) head: Range<usize>,
    pub(super) block: Statement,
}

#[derive(Debug)]
pub(super) enum Action {
    Empty,
    Expression(Expression),
    Variables(Vec<Variable>),
    Function(Box<Function>),
    Block(Vec<Statement>),
    If(Expression, Box<Statement>, Option<Box<Statement>>),
    /// The head in the order of the source, and the body.
    For(
        Start,
        Option<Expression>,
        Option<Expression>,
        Box<Statement>,
    ),
    ForIn(Box<ForIn>),
    While(Expression, Box<Statement>),
    DoWhile(Box<Statement>, Expression),
    /// The label.
    Break(Option<String>),
    /// The label.
    Continue(Option<String>),
    Return(Option<Expression>),
    Throw(Expression),
    With(Expression, Box<Statement>),
    /// The cases. `default` has no test.
    Switch(Expression, Vec<(Option<Expression>, Vec<Statement>)>),
    Labelled(String, Box<Statement>),
    Try(Box<Statement>, Vec<Catch>, Option<Box<Statement>>),
}

/// A part of the tree.
#[derive(Clone, Copy)]
pub(super) enum Node<'t> {
    Expression(&'t Expression),
    Statement(&'t Statement),
}

/// Visit the direct children of a node in the order of the source. The body
/// of a function counts as a child of the function.
pub(super) fn children<'t>(node: Node<'t>, visit: &mut dyn FnMut(Node<'t>)) {
    match node {
        Node::Expression(expression) => match &expression.kind {
            Kind::Constant(_) | Kind::Regex { .. } | Kind::This | Kind::Name(_) => {}
            Kind::Array(items) | Kind::Comma(items) => {
                items.iter().for_each(|item| visit(Node::Expression(item)));
            }
            Kind::Object(properties) => {
                for property in properties {
                    visit(Node::Expression(&property.value));
                }
            }
            Kind::Function(function) => body(function, visit),
            Kind::Member(object, ..) => visit(Node::Expression(object)),
            Kind::Unary(_, operand) | Kind::Update(operand) => visit(Node::Expression(operand)),
            Kind::Index(left, right)
            | Kind::Binary(_, left, right)
            | Kind::Assign(_, left, right) => {
                visit(Node::Expression(left));
                visit(Node::Expression(right));
            }
            Kind::Call(callee, arguments, _) | Kind::New(callee, arguments) => {
                visit(Node::Expression(callee));
                arguments
                    .iter()
                    .for_each(|item| visit(Node::Expression(item)));
            }
            Kind::Conditional(parts) => {
                parts.iter().for_each(|item| visit(Node::Expression(item)));
            }
        },
        Node::Statement(statement) => match &statement.kind {
            Action::Empty | Action::Break(_) | Action::Continue(_) => {}
            Action::Expression(value) | Action::Throw(value) => visit(Node::Expression(value)),
            Action::Return(value) => {
                value.iter().for_each(|item| visit(Node::Expression(item)));
            }
            Action::Variables(list) => variables(list, visit),
            Action::Function(function) => body(function, visit),
            Action::Block(list) => list.iter().for_each(|item| visit(Node::Statement(item))),
            Action::If(test, yes, no) => {
                visit(Node::Expression(test));
                visit(Node::Statement(yes));
                no.iter().for_each(|item| visit(Node::Statement(item)));
            }
            Action::For(first, test, update, inner) => {
                start(first, visit);
                for part in [test, update].into_iter().flatten() {
                    visit(Node::Expression(part));
                }
                visit(Node::Statement(inner));
            }
            Action::ForIn(head) => {
                start(&head.target, visit);
                visit(Node::Expression(&head.object));
                visit(Node::Statement(&head.body));
            }
            Action::While(test, inner) | Action::With(test, inner) => {
                visit(Node::Expression(test));
                visit(Node::Statement(inner));
            }
            Action::DoWhile(inner, test) => {
                visit(Node::Statement(inner));
                visit(Node::Expression(test));
            }
            Action::Switch(value, cases) => {
                visit(Node::Expression(value));
                for (test, list) in cases {
                    test.iter().for_each(|item| visit(Node::Expression(item)));
                    list.iter().for_each(|item| visit(Node::Statement(item)));
                }
            }
            Action::Labelled(_, inner) => visit(Node::Statement(inner)),
            Action::Try(block, clauses, last) => {
                visit(Node::Statement(block));
                for clause in clauses {
                    if let Some(guard) = &clause.guard {
                        visit(Node::Expression(guard));
                    }
                    visit(Node::Statement(&clause.block));
                }
                last.iter().for_each(|item| visit(Node::Statement(item)));
            }
        },
    }
}
fn body<'t>(function: &'t Function, visit: &mut dyn FnMut(Node<'t>)) {
    match &function.body {
        Body::Block(list) => list.iter().for_each(|item| visit(Node::Statement(item))),
        Body::Value(value) => visit(Node::Expression(value)),
    }
}
fn variables<'t>(list: &'t [Variable], visit: &mut dyn FnMut(Node<'t>)) {
    for value in list.iter().filter_map(|variable| variable.value.as_ref()) {
        visit(Node::Expression(value));
    }
}
fn start<'t>(start: &'t Start, visit: &mut dyn FnMut(Node<'t>)) {
    match start {
        Start::None => {}
        Start::Variables(list) => variables(list, visit),
        Start::Expression(value) => visit(Node::Expression(value)),
    }
}

/// The function that a node defines.
pub(super) fn function_of(node: Node<'_>) -> Option<&Function> {
    match node {
        Node::Expression(Expression {
            kind: Kind::Function(function),
            ..
        })
        | Node::Statement(Statement {
            kind: Action::Function(function),
            ..
        }) => Some(function),
        _ => None,
    }
}

// -------------------------------------------------------------------- tokens

#[derive(Clone, Debug, PartialEq)]
enum Token {
    End,
    /// A name or a reserved word. A word with an escape is never reserved.
    Word(String, bool),
    /// A number, and whether it has a point.
    Number(f64, bool),
    Text(String),
    Mark(&'static str),
}

/// Longer marks come first.
const MARKS: &[&str] = &[
    ">>>=", "===", "!==", ">>>", "<<=", ">>=", "==", "!=", "<=", ">=", "&&", "||", "++", "--",
    "+=", "-=", "*=", "%=", "&=", "|=", "^=", "/=", "<<", ">>", "{", "}", "(", ")", "[", "]", ".",
    ";", ",", "<", ">", "+", "-", "*", "%", "&", "|", "^", "!", "~", "?", ":", "=", "/",
];

const RESERVED: &[&str] = &[
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "new",
    "null",
    "return",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
];

/// The binary operators with their precedence.
const BINARY: &[(&str, u8)] = &[
    ("||", 1),
    ("&&", 2),
    ("|", 3),
    ("^", 4),
    ("&", 5),
    ("==", 6),
    ("!=", 6),
    ("===", 6),
    ("!==", 6),
    ("<", 7),
    (">", 7),
    ("<=", 7),
    (">=", 7),
    ("instanceof", 7),
    ("in", 7),
    ("<<", 8),
    (">>", 8),
    (">>>", 8),
    ("+", 9),
    ("-", 9),
    ("*", 10),
    ("/", 10),
    ("%", 10),
];

const ASSIGNMENTS: &[&str] = &[
    "=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>=", ">>>=",
];

fn is_line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}
fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{FEFF}'
}
fn starts_name(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}
fn continues_name(c: char) -> bool {
    starts_name(c) || c.is_alphanumeric() || matches!(c, '\u{200C}' | '\u{200D}')
}

// -------------------------------------------------------------------- parser

// Every pass over the tree recurses, here and in the engine. These are the
// parts of the stack that the engine needs for one level, in KB. They were
// measured with chains and nestings of every kind, and rounded up.
const STATEMENT: usize = 6;
pub(super) const EXPRESSION: usize = 35;
pub(super) const FUNCTION: usize = 35;
/// An operator of a chain such as `a || b || c`, or a property access. Each one
/// puts the operand before it one level deeper.
const OPERATOR: usize = 4;

/// A call of `EITHER` in the rewritten text, with the functions it gets, in
/// addition to the operators that it replaces.
pub(super) const DOUBT: usize = 100;

/// How many times as much unoptimised code needs for the same script.
pub(super) const UNOPTIMISED: usize = if cfg!(debug_assertions) { 4 } else { 1 };
/// What a script can use on any thread.
pub(super) const USUAL_NEED: usize = (1 << 10) / UNOPTIMISED;

struct Parser<'s> {
    source: &'s str,
    token: Token,
    /// The range of the current token.
    range: Range<usize>,
    /// The end of the token before.
    end: usize,
    /// Whether a line ends before the current token.
    new_line: bool,
    /// The stack in KB for the statements and expressions around this place.
    depth: usize,
    /// The stack in KB for the parts that have been read, below this place.
    need: usize,
    /// How large the sum of both can be.
    limit: usize,
    /// Whether the parser is inside of a function.
    in_function: bool,
    /// Whether "use strict" holds.
    strict: bool,
    /// The number of blocks around the current place in its function.
    blocks: usize,
}

/// Read a script that doesn't need more than `limit` KB of the stack. The
/// result contains what it needs.
pub(super) fn parse(source: &str, limit: usize) -> Parsed<(Vec<Statement>, usize)> {
    let mut parser = Parser {
        source,
        token: Token::End,
        range: 0..0,
        end: 0,
        new_line: false,
        depth: 0,
        need: 0,
        limit,
        in_function: false,
        strict: false,
        blocks: 0,
    };
    parser.advance()?;
    let mut statements = Vec::new();
    while parser.token != Token::End {
        let statement = parser.statement(true)?;
        parser.directive(&statements, &statement);
        statements.push(statement);
    }
    Ok((statements, parser.need))
}

impl Parser<'_> {
    fn error<T>(&self, message: impl Into<String>) -> Parsed<T> {
        self.error_at(message, self.range.start)
    }
    fn error_at<T>(&self, message: impl Into<String>, position: usize) -> Parsed<T> {
        Err(SyntaxError {
            message: message.into(),
            position,
            fault: Fault::Syntax,
        })
    }
    fn expected<T>(&self, what: &str) -> Parsed<T> {
        let found = match &self.token {
            Token::End => "the end of the script",
            _ => &self.source[self.range.clone()],
        };
        self.error(format!("Expected {what} but found {found}"))
    }

    // ------------------------------------------------------------- characters

    fn advance(&mut self) -> Parsed<()> {
        self.end = self.range.end;
        self.new_line = false;
        let mut position = self.end;
        loop {
            let rest = &self.source[position..];
            let Some(c) = rest.chars().next() else {
                break;
            };
            if is_space(c) || is_line_end(c) {
                self.new_line |= is_line_end(c);
                position += c.len_utf8();
            } else if rest.starts_with("//") {
                position += rest.find(is_line_end).unwrap_or(rest.len());
            } else if let Some(inner) = rest.strip_prefix("/*") {
                let Some(length) = inner.find("*/") else {
                    return self.error_at("A comment isn't closed", position);
                };
                self.new_line |= inner[..length].contains(is_line_end);
                position += length + 4;
            } else {
                break;
            }
        }
        self.scan(position)
    }

    fn scan(&mut self, position: usize) -> Parsed<()> {
        let rest = &self.source[position..];
        let Some(c) = rest.chars().next() else {
            self.token = Token::End;
            self.range = position..position;
            return Ok(());
        };
        let (token, length) = if starts_name(c) || c == '\\' {
            self.word(position)?
        } else if c.is_ascii_digit()
            || (c == '.' && rest[1..].starts_with(|c: char| c.is_ascii_digit()))
        {
            self.number(position)?
        } else if matches!(c, '"' | '\'') {
            self.text(position, c)?
        } else {
            match MARKS.iter().find(|mark| rest.starts_with(**mark)) {
                Some(mark) => (Token::Mark(mark), mark.len()),
                None => return self.error_at(format!("Unexpected character {c}"), position),
            }
        };
        self.token = token;
        self.range = position..position + length;
        Ok(())
    }

    fn word(&self, position: usize) -> Parsed<(Token, usize)> {
        let mut name = String::new();
        let mut plain = true;
        let mut at = position;
        while let Some(c) = self.source[at..].chars().next() {
            let (c, length) = if c == '\\' {
                plain = false;
                let code = self.source[at..]
                    .strip_prefix("\\u")
                    .and_then(|digits| hex(digits, 4))
                    .and_then(char::from_u32);
                match code {
                    Some(code) => (code, 6),
                    None => return self.error_at("Invalid escape in a name", at),
                }
            } else {
                (c, c.len_utf8())
            };
            let fits = if name.is_empty() {
                starts_name(c)
            } else {
                continues_name(c)
            };
            if !fits {
                if !plain && length == 6 {
                    return self.error_at("Invalid character in a name", at);
                }
                break;
            }
            name.push(c);
            at += length;
        }
        Ok((Token::Word(name, plain), at - position))
    }

    fn number(&self, position: usize) -> Parsed<(Token, usize)> {
        let rest = &self.source[position..];
        let digits = |text: &str, radix: u32| {
            text.find(|c: char| !c.is_digit(radix))
                .unwrap_or(text.len())
        };
        let (value, length) = if rest.starts_with("0x") || rest.starts_with("0X") {
            let count = digits(&rest[2..], 16);
            if count == 0 {
                return self.error_at("A number without digits", position);
            }
            (radix_value(&rest[2..2 + count], 16), 2 + count)
        } else {
            let whole = digits(rest, 10);
            let octal = whole > 1 && rest.starts_with('0') && digits(rest, 8) == whole;
            if octal {
                (radix_value(&rest[1..whole], 8), whole)
            } else {
                let mut length = whole;
                if rest[length..].starts_with('.') {
                    length += 1 + digits(&rest[length + 1..], 10);
                }
                if rest[length..].starts_with(['e', 'E']) {
                    let sign = 1 + usize::from(rest[length + 1..].starts_with(['+', '-']));
                    let count = digits(&rest[length + sign..], 10);
                    if count > 0 {
                        length += sign + count;
                    }
                }
                let number = rest[..length].parse().unwrap_or(f64::NAN);
                let point = rest[..length].contains('.');
                return self.after_number(Token::Number(number, point), position, length);
            }
        };
        self.after_number(Token::Number(value, false), position, length)
    }

    fn after_number(&self, token: Token, position: usize, length: usize) -> Parsed<(Token, usize)> {
        let end = position + length;
        if self.source[end..].starts_with(|c| continues_name(c) || c == '\\') {
            return self.error_at("Missing space after a number", end);
        }
        Ok((token, length))
    }

    fn text(&self, position: usize, quote: char) -> Parsed<(Token, usize)> {
        let mut units: Vec<u16> = Vec::new();
        let mut at = position + 1;
        loop {
            let rest = &self.source[at..];
            let Some(c) = rest.chars().next().filter(|c| !matches!(c, '\n' | '\r')) else {
                return self.error_at("A string isn't closed", position);
            };
            at += c.len_utf8();
            if c == quote {
                let value = String::from_utf16_lossy(&units);
                return Ok((Token::Text(value), at - position));
            }
            if c != '\\' {
                units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
                continue;
            }
            let rest = &self.source[at..];
            let Some(escaped) = rest.chars().next() else {
                return self.error_at("A string isn't closed", position);
            };
            at += escaped.len_utf8();
            match escaped {
                '\r' if rest.starts_with("\r\n") => at += 1,
                c if is_line_end(c) => {}
                'x' | 'u' => {
                    let count = if escaped == 'x' { 2 } else { 4 };
                    let Some(code) = hex(&rest[1..], count) else {
                        return self.error_at("Invalid hexadecimal escape", at);
                    };
                    units.push(code as u16);
                    at += count;
                }
                '0'..='7' => {
                    let most = if escaped <= '3' { 3 } else { 2 };
                    let count = rest
                        .bytes()
                        .take(most)
                        .take_while(|digit| matches!(digit, b'0'..=b'7'))
                        .count();
                    units.push(radix_value(&rest[..count], 8) as u16);
                    at += count - 1;
                }
                other => {
                    let c = match other {
                        'b' => '\u{8}',
                        't' => '\t',
                        'n' => '\n',
                        'v' => '\u{B}',
                        'f' => '\u{C}',
                        'r' => '\r',
                        other => other,
                    };
                    units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
                }
            }
        }
    }

    /// A regular expression in place of the current mark, a slash.
    fn regex(&mut self) -> Parsed<Expression> {
        let start = self.range.start;
        let rest = &self.source[start..];
        let (mut escaped, mut in_class) = (false, false);
        let mut end = None;
        for (index, c) in rest.char_indices().skip(1) {
            match c {
                c if is_line_end(c) => break,
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '[' => in_class = true,
                ']' => in_class = false,
                '/' if !in_class => {
                    end = Some(index + 1);
                    break;
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            return self.error("A regular expression isn't closed");
        };
        let flags = &rest[end..];
        let flags = &flags[..flags.find(|c| !continues_name(c)).unwrap_or(flags.len())];
        let repeated = |flag: char| flags.chars().filter(|other| *other == flag).count() > 1;
        if flags
            .chars()
            .any(|flag| !"gim".contains(flag) || repeated(flag))
        {
            return self.error_at(
                format!("Invalid flags of a regular expression: {flags}"),
                start + end,
            );
        }
        let expression: Vec<_> = rest[1..end - 1].encode_utf16().collect();
        let shape = Shape::of(&expression);
        if let Some(reason) = shape.rejected {
            return self.error_at(format!("A regular expression has {reason}"), start);
        }
        if let Some(reason) = shape.only_accepted_there {
            return Err(SyntaxError {
                message: format!("A regular expression has {reason}, which is not available"),
                position: start,
                fault: Fault::Unavailable,
            });
        }
        let plain = shape.is_plain(flags);
        let global = flags.contains('g');
        self.range = start..start + end + flags.len();
        let range = self.range.clone();
        self.advance()?;
        Ok(Expression::new(range, Kind::Regex { plain, global }))
    }

    // ----------------------------------------------------------------- tokens

    fn is(&self, text: &str) -> bool {
        match &self.token {
            Token::Mark(mark) => *mark == text,
            Token::Word(word, plain) => *plain && word == text,
            _ => false,
        }
    }
    /// Skip a mark or a word if it comes next.
    fn skip(&mut self, text: &str) -> Parsed<bool> {
        let found = self.is(text);
        if found {
            self.advance()?;
        }
        Ok(found)
    }
    fn expect(&mut self, text: &str) -> Parsed<()> {
        if self.skip(text)? {
            Ok(())
        } else {
            self.expected(text)
        }
    }
    /// A name that isn't reserved.
    fn name(&mut self) -> Parsed<String> {
        match &self.token {
            Token::Word(name, plain) if !*plain || !RESERVED.contains(&name.as_str()) => {
                let name = name.clone();
                self.advance()?;
                Ok(name)
            }
            _ => self.expected("a name"),
        }
    }
    /// The end of a statement, which a line end can replace.
    fn semicolon(&mut self) -> Parsed<()> {
        if self.skip(";")? || self.is("}") || self.new_line || self.token == Token::End {
            Ok(())
        } else {
            self.expected(";")
        }
    }

    /// Read a part that is one level deeper and needs `cost` KB of the stack.
    fn deeper<T>(&mut self, cost: usize, read: impl FnOnce(&mut Self) -> Parsed<T>) -> Parsed<T> {
        let before = std::mem::take(&mut self.need);
        self.depth += cost;
        self.check_need()?;
        let result = read(self);
        self.depth -= cost;
        self.need = before.max(self.need + cost);
        result
    }

    /// Put everything since the last `deeper` one level deeper.
    fn add_operator(&mut self) -> Parsed<()> {
        self.need += OPERATOR;
        self.check_need()
    }

    fn check_need(&self) -> Parsed<()> {
        if self.depth + self.need <= self.limit {
            return Ok(());
        }
        Err(SyntaxError {
            message: unavailable(DEEP),
            position: self.range.start,
            fault: Fault::Deep,
        })
    }

    // ------------------------------------------------------------- statements

    fn statement(&mut self, function_allowed: bool) -> Parsed<Statement> {
        let start = self.range.start;
        let kind = self.deeper(STATEMENT, |parser| parser.action(function_allowed))?;
        Ok(Statement {
            range: start..self.end,
            kind,
            flow: OnceCell::new(),
        })
    }
    fn inner(&mut self) -> Parsed<Box<Statement>> {
        self.statement(false).map(Box::new)
    }

    fn block(&mut self) -> Parsed<Statement> {
        if !self.is("{") {
            return self.expected("{");
        }
        self.statement(false)
    }
    /// Statements up to a closing brace.
    fn list(&mut self) -> Parsed<Vec<Statement>> {
        let mut list = Vec::new();
        while !self.skip("}")? {
            if self.token == Token::End {
                return self.expected("}");
            }
            let statement = self.statement(true)?;
            if self.blocks == 0 {
                self.directive(&list, &statement);
            }
            list.push(statement);
        }
        Ok(list)
    }

    /// Notice "use strict" among the texts at the start of a function.
    fn directive(&mut self, before: &[Statement], statement: &Statement) {
        let text = |statement: &Statement| match &statement.kind {
            Action::Expression(Expression {
                kind: Kind::Constant(Constant::Text(text)),
                ..
            }) => Some(text.clone()),
            _ => None,
        };
        if text(statement).is_some_and(|text| text == "use strict")
            && before.iter().all(|statement| text(statement).is_some())
        {
            self.strict = true;
        }
    }

    fn condition(&mut self) -> Parsed<Expression> {
        self.expect("(")?;
        let test = self.expression(true)?;
        self.expect(")")?;
        Ok(test)
    }

    fn action(&mut self, function_allowed: bool) -> Parsed<Action> {
        let word = match &self.token {
            Token::Mark("{") => {
                self.advance()?;
                self.blocks += 1;
                let list = self.list();
                self.blocks -= 1;
                return list.map(Action::Block);
            }
            Token::Mark(";") => {
                self.advance()?;
                return Ok(Action::Empty);
            }
            Token::Word(word, true) => word.clone(),
            _ => return self.expression_statement(),
        };
        match word.as_str() {
            "var" => {
                self.advance()?;
                let list = self.variables(true)?;
                self.semicolon()?;
                Ok(Action::Variables(list))
            }
            "function" => {
                let start = self.range.start;
                let function = self.function(false)?;
                if !function_allowed || (self.strict && self.blocks > 0) {
                    return self.error_at("A function can't be declared here", start);
                }
                if function.name.is_none() {
                    // Nashorn takes it for an expression.
                    return Ok(Action::Expression(Expression::new(
                        start..self.end,
                        Kind::Function(Box::new(function)),
                    )));
                }
                Ok(Action::Function(Box::new(function)))
            }
            "if" => {
                self.advance()?;
                let test = self.condition()?;
                let yes = self.inner()?;
                let no = if self.skip("else")? {
                    Some(self.inner()?)
                } else {
                    None
                };
                Ok(Action::If(test, yes, no))
            }
            "for" => self.for_loop(),
            "while" => {
                self.advance()?;
                Ok(Action::While(self.condition()?, self.inner()?))
            }
            "do" => {
                self.advance()?;
                let inner = self.inner()?;
                self.expect("while")?;
                let test = self.condition()?;
                self.skip(";")?;
                Ok(Action::DoWhile(inner, test))
            }
            "break" | "continue" => {
                let ends = self.is("break");
                self.advance()?;
                let label = if !self.new_line && matches!(self.token, Token::Word(..)) {
                    Some(self.name()?)
                } else {
                    None
                };
                self.semicolon()?;
                Ok(if ends {
                    Action::Break(label)
                } else {
                    Action::Continue(label)
                })
            }
            "return" => {
                if !self.in_function {
                    return self.error("return outside of a function");
                }
                self.advance()?;
                let ends =
                    self.new_line || self.is(";") || self.is("}") || self.token == Token::End;
                let value = if ends {
                    None
                } else {
                    Some(self.expression(true)?)
                };
                self.semicolon()?;
                Ok(Action::Return(value))
            }
            "throw" => {
                self.advance()?;
                if self.new_line {
                    return self.error("Expected a value but found the end of the line");
                }
                let value = self.expression(true)?;
                self.semicolon()?;
                Ok(Action::Throw(value))
            }
            "with" => {
                self.advance()?;
                Ok(Action::With(self.condition()?, self.inner()?))
            }
            "switch" => self.switch(),
            "try" => self.attempt(),
            "debugger" => {
                self.advance()?;
                self.semicolon()?;
                Ok(Action::Empty)
            }
            _ => self.expression_statement(),
        }
    }

    fn expression_statement(&mut self) -> Parsed<Action> {
        let value = self.expression(true)?;
        if let Kind::Name(name) = &value.kind {
            // A name in parentheses isn't a label.
            if self.is(":") && self.source[value.range.clone()].starts_with(|c| c != '(') {
                self.advance()?;
                let inner = Box::new(self.statement(true)?);
                return Ok(Action::Labelled(name.clone(), inner));
            }
        }
        self.semicolon()?;
        Ok(Action::Expression(value))
    }

    fn variables(&mut self, with_in: bool) -> Parsed<Vec<Variable>> {
        let mut list = Vec::new();
        loop {
            let name = self.name()?;
            let value = if self.skip("=")? {
                Some(self.assignment(with_in)?)
            } else {
                None
            };
            list.push(Variable { name, value });
            if !self.skip(",")? {
                return Ok(list);
            }
        }
    }

    fn for_loop(&mut self) -> Parsed<Action> {
        self.advance()?;
        let each = self.skip("each")?;
        self.expect("(")?;
        let start = if self.is(";") {
            Start::None
        } else if self.skip("var")? {
            Start::Variables(self.variables(false)?)
        } else {
            Start::Expression(self.expression(false)?)
        };
        if self.is("in") {
            match &start {
                Start::Variables(list) if list.len() != 1 => {
                    return self.error("Only one variable is allowed in a for..in loop")
                }
                Start::Expression(target) => self.check_target(target)?,
                _ => {}
            }
            self.advance()?;
            let object = self.expression(true)?;
            self.expect(")")?;
            let body = self.statement(false)?;
            return Ok(Action::ForIn(Box::new(ForIn {
                each,
                target: start,
                object,
                body,
            })));
        }
        if each {
            return self.expected("in");
        }
        self.expect(";")?;
        let mut part = |close: &str| -> Parsed<Option<Expression>> {
            let value = if self.is(close) {
                None
            } else {
                Some(self.expression(true)?)
            };
            self.expect(close)?;
            Ok(value)
        };
        let test = part(";")?;
        let update = part(")")?;
        Ok(Action::For(start, test, update, self.inner()?))
    }

    fn switch(&mut self) -> Parsed<Action> {
        self.advance()?;
        let value = self.condition()?;
        self.expect("{")?;
        self.blocks += 1;
        let mut cases: Vec<(Option<Expression>, Vec<Statement>)> = Vec::new();
        while !self.skip("}")? {
            let test = if self.skip("default")? {
                if cases.iter().any(|(test, _)| test.is_none()) {
                    return self.error("The switch already has a default case");
                }
                None
            } else {
                self.expect("case")?;
                Some(self.expression(true)?)
            };
            self.expect(":")?;
            let mut list = Vec::new();
            while !self.is("case") && !self.is("default") && !self.is("}") {
                list.push(self.statement(true)?);
            }
            cases.push((test, list));
        }
        self.blocks -= 1;
        Ok(Action::Switch(value, cases))
    }

    fn attempt(&mut self) -> Parsed<Action> {
        let start = self.range.start;
        self.advance()?;
        let block = Box::new(self.block()?);
        let mut clauses: Vec<Catch> = Vec::new();
        while self.is("catch") && clauses.last().is_none_or(|clause| clause.guard.is_some()) {
            let head = self.range.start;
            self.advance()?;
            self.expect("(")?;
            let name = self.name()?;
            let guard = if self.skip("if")? {
                Some(self.expression(true)?)
            } else {
                None
            };
            self.expect(")")?;
            let head = head..self.range.start;
            let block = self.block()?;
            clauses.push(Catch {
                name,
                guard,
                head,
                block,
            });
        }
        let last = if self.skip("finally")? {
            Some(Box::new(self.block()?))
        } else {
            None
        };
        if clauses.is_empty() && last.is_none() {
            return self.error_at("Missing catch or finally after try", start);
        }
        Ok(Action::Try(block, clauses, last))
    }

    /// A function from the word `function`, or an accessor from its name.
    fn function(&mut self, accessor: bool) -> Parsed<Function> {
        let start = self.range.start;
        let name = if accessor {
            None
        } else {
            self.expect("function")?;
            if self.is("(") {
                None
            } else {
                Some(self.name()?)
            }
        };
        let head = start..self.range.start;
        self.expect("(")?;
        let mut parameters = Vec::new();
        if !self.is(")") {
            parameters.push(self.name()?);
            while self.skip(",")? {
                parameters.push(self.name()?);
            }
        }
        self.expect(")")?;
        let outside = (self.in_function, self.strict, self.blocks);
        self.in_function = true;
        self.blocks = 0;
        let block = self.skip("{")?;
        let body = self.deeper(FUNCTION, |parser| {
            if block {
                parser.list().map(Body::Block)
            } else {
                parser.assignment(true).map(Body::Value)
            }
        });
        (self.in_function, self.strict, self.blocks) = outside;
        Ok(Function {
            name,
            head,
            range: start..self.end,
            parameters,
            body: body?,
        })
    }

    // ------------------------------------------------------------ expressions

    fn expression(&mut self, with_in: bool) -> Parsed<Expression> {
        let before = std::mem::take(&mut self.need);
        let first = self.assignment(with_in)?;
        let start = first.range.start;
        let mut items = vec![first];
        while self.skip(",")? {
            items.push(self.assignment(with_in)?);
            self.add_operator()?;
        }
        self.need = self.need.max(before);
        if items.len() == 1 {
            return Ok(items.remove(0));
        }
        Ok(Expression::new(start..self.end, Kind::Comma(items)))
    }

    fn check_target(&self, target: &Expression) -> Parsed<()> {
        if matches!(
            target.kind,
            Kind::Name(_) | Kind::Member(..) | Kind::Index(..)
        ) {
            Ok(())
        } else {
            self.error_at("Invalid target of an assignment", target.range.start)
        }
    }

    fn assignment(&mut self, with_in: bool) -> Parsed<Expression> {
        self.deeper(EXPRESSION, |parser| {
            let start = parser.range.start;
            let left = parser.conditional(with_in)?;
            let Token::Mark(mark) = parser.token else {
                return Ok(left);
            };
            if !ASSIGNMENTS.contains(&mark) {
                return Ok(left);
            }
            parser.check_target(&left)?;
            parser.advance()?;
            let right = parser.assignment(with_in)?;
            Ok(Expression::new(
                start..parser.end,
                Kind::Assign(mark, Box::new(left), Box::new(right)),
            ))
        })
    }

    fn conditional(&mut self, with_in: bool) -> Parsed<Expression> {
        let start = self.range.start;
        let test = self.binary(0, with_in)?;
        if !self.skip("?")? {
            return Ok(test);
        }
        let yes = self.assignment(true)?;
        self.expect(":")?;
        let no = self.assignment(with_in)?;
        Ok(Expression::new(
            start..self.end,
            Kind::Conditional(Box::new([test, yes, no])),
        ))
    }

    fn operator(&self, with_in: bool) -> Option<(&'static str, u8)> {
        BINARY
            .iter()
            .find(|(text, _)| self.is(text) && (with_in || *text != "in"))
            .copied()
    }

    fn binary(&mut self, least: u8, with_in: bool) -> Parsed<Expression> {
        let start = self.range.start;
        let before = std::mem::take(&mut self.need);
        let mut left = self.unary()?;
        while let Some((operator, level)) = self.operator(with_in).filter(|(_, l)| *l > least) {
            self.advance()?;
            let right = self.binary(level, with_in)?;
            self.add_operator()?;
            left = Expression::new(
                start..self.end,
                Kind::Binary(operator, Box::new(left), Box::new(right)),
            );
        }
        self.need = self.need.max(before);
        Ok(left)
    }

    fn unary(&mut self) -> Parsed<Expression> {
        let start = self.range.start;
        for operator in ["++", "--"] {
            if self.skip(operator)? {
                let target = self.deeper(OPERATOR, Self::unary)?;
                self.check_target(&target)?;
                return Ok(Expression::new(
                    start..self.end,
                    Kind::Update(Box::new(target)),
                ));
            }
        }
        for operator in ["delete", "void", "typeof", "+", "-", "~", "!"] {
            if self.skip(operator)? {
                let operand = self.deeper(OPERATOR, Self::unary)?;
                return Ok(Expression::new(
                    start..self.end,
                    Kind::Unary(operator, Box::new(operand)),
                ));
            }
        }
        let target = self.member(true)?;
        if !self.new_line && (self.is("++") || self.is("--")) {
            self.check_target(&target)?;
            self.advance()?;
            return Ok(Expression::new(
                start..self.end,
                Kind::Update(Box::new(target)),
            ));
        }
        Ok(target)
    }

    fn arguments(&mut self) -> Parsed<Vec<Expression>> {
        let mut list = Vec::new();
        if self.skip(")")? {
            return Ok(list);
        }
        loop {
            list.push(self.assignment(true)?);
            if self.skip(")")? {
                return Ok(list);
            }
            self.expect(",")?;
        }
    }

    /// Property accesses and, outside of the class of `new`, calls.
    fn member(&mut self, calls: bool) -> Parsed<Expression> {
        let start = self.range.start;
        let before = std::mem::take(&mut self.need);
        let mut object = if self.is("new") {
            self.creation()?
        } else {
            self.primary()?
        };
        loop {
            let kind = if self.skip(".")? {
                let at = self.range.clone();
                let Token::Word(name, _) = &self.token else {
                    return self.expected("a name");
                };
                let name = name.clone();
                self.advance()?;
                Kind::Member(Box::new(object), name, at)
            } else if self.skip("[")? {
                let index = self.expression(true)?;
                self.expect("]")?;
                Kind::Index(Box::new(object), Box::new(index))
            } else if calls && self.is("(") {
                let open = self.range.end;
                self.advance()?;
                let arguments = self.arguments()?;
                Kind::Call(Box::new(object), arguments, open..self.end - 1)
            } else {
                self.need = self.need.max(before);
                return Ok(object);
            };
            self.add_operator()?;
            object = Expression::new(start..self.end, kind);
        }
    }

    fn creation(&mut self) -> Parsed<Expression> {
        let start = self.range.start;
        self.advance()?;
        let class = self.deeper(OPERATOR, |parser| parser.member(false))?;
        let arguments = if self.skip("(")? {
            self.arguments()?
        } else {
            Vec::new()
        };
        if self.is("{") {
            return Err(SyntaxError {
                message: unavailable("An object after new, which implements a Java class,"),
                position: self.range.start,
                fault: Fault::Unavailable,
            });
        }
        Ok(Expression::new(
            start..self.end,
            Kind::New(Box::new(class), arguments),
        ))
    }

    fn primary(&mut self) -> Parsed<Expression> {
        let start = self.range.start;
        let kind = match &self.token {
            Token::Number(value, false) => Kind::Constant(Constant::Number(*value)),
            Token::Number(value, true) => Kind::Constant(Constant::Fraction(*value)),
            Token::Text(value) => Kind::Constant(Constant::Text(value.clone())),
            Token::Mark("(") => {
                self.advance()?;
                let mut inner = self.expression(true)?;
                self.expect(")")?;
                inner.range = start..self.end;
                return Ok(inner);
            }
            Token::Mark("[") => {
                self.advance()?;
                let mut items = Vec::new();
                while !self.skip("]")? {
                    if self.skip(",")? {
                        continue;
                    }
                    items.push(self.assignment(true)?);
                    if !self.is("]") {
                        self.expect(",")?;
                    }
                }
                return Ok(Expression::new(start..self.end, Kind::Array(items)));
            }
            Token::Mark("{") => {
                self.advance()?;
                let kind = Kind::Object(self.properties()?);
                return Ok(Expression::new(start..self.end, kind));
            }
            Token::Mark("/" | "/=") => return self.regex(),
            Token::Word(word, true) => match word.as_str() {
                "function" => {
                    let function = self.function(false)?;
                    return Ok(Expression::new(
                        start..self.end,
                        Kind::Function(Box::new(function)),
                    ));
                }
                "this" => Kind::This,
                "null" => Kind::Constant(Constant::Null),
                "true" => Kind::Constant(Constant::Boolean(true)),
                "false" => Kind::Constant(Constant::Boolean(false)),
                word if RESERVED.contains(&word) => return self.expected("an operand"),
                word => Kind::Name(word.to_owned()),
            },
            Token::Word(word, false) => Kind::Name(word.clone()),
            _ => return self.expected("an operand"),
        };
        self.advance()?;
        Ok(Expression::new(start..self.end, kind))
    }

    fn properties(&mut self) -> Parsed<Vec<Property>> {
        let mut list = Vec::new();
        while !self.skip("}")? {
            let word = match &self.token {
                Token::Word(word, true) => Some(word.clone()),
                _ => None,
            };
            let mut name = self.property_name()?;
            let accessor = word.is_some_and(|word| word == "get" || word == "set") && !self.is(":");
            let value = if accessor {
                name = self.property_name()?;
                let function = self.deeper(EXPRESSION, |parser| parser.function(true))?;
                Expression::new(function.range.clone(), Kind::Function(Box::new(function)))
            } else {
                self.expect(":")?;
                self.assignment(true)?
            };
            list.push(Property {
                name,
                accessor,
                value,
            });
            if !self.is("}") {
                self.expect(",")?;
            }
        }
        Ok(list)
    }

    fn property_name(&mut self) -> Parsed<String> {
        let name = match &self.token {
            Token::Word(word, _) => word.clone(),
            Token::Text(text) => text.clone(),
            Token::Number(number, _) => number.to_string(),
            _ => return self.expected("the name of a property"),
        };
        self.advance()?;
        Ok(name)
    }
}

/// The value of a fixed number of hexadecimal digits.
fn hex(text: &str, count: usize) -> Option<u32> {
    let digits = text.get(..count)?;
    if digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        u32::from_str_radix(digits, 16).ok()
    } else {
        None
    }
}
fn radix_value(digits: &str, radix: u32) -> f64 {
    digits.chars().fold(0.0, |value, digit| {
        value * f64::from(radix) + f64::from(digit.to_digit(radix).unwrap_or(0))
    })
}
