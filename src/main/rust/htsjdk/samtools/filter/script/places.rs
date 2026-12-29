//! Places in the source of a script, for the errors that name them.
//!
//! Nashorn names the statement `throw`, the name that is not defined, and what
//! a call wanted to call. The engine knows less of this, and its columns are
//! those of the rewritten text, see `rewrite`. The lines are the same in both.

use super::{
    constants::folded,
    syntax::{children, parse, Action, Constant, Expression, Kind, Node, Statement, USUAL_NEED},
};
use crate::htsjdk::samtools::util::java17_decimal::doubleToString;

/// The line of a position, from one on, and the column, from zero on in units
/// of UTF-16.
fn line_and_column(source: &str, position: usize) -> (usize, usize) {
    let before = &source[..position];
    let returns = before.matches('\r').count() - before.matches("\r\n").count();
    let ends = before.matches(['\n', '\u{2028}', '\u{2029}']).count() + returns;
    let start = before.rfind(['\n', '\r']).map_or(0, |end| end + 1);
    (ends + 1, before[start..].encode_utf16().count())
}

/// The texts of a script, which an error needs.
pub(crate) struct Texts {
    pub(crate) source: String,
    /// What the engine has run.
    pub(crate) run: [String; 2],
}

impl Texts {
    /// What a failed call wanted to call, as Nashorn writes it, and the line
    /// where the call starts. The engine names the place of the parenthesis, or of
    /// the word `new` if `creates` is true.
    pub(crate) fn callee(
        &self,
        creates: bool,
        line: usize,
        column: usize,
    ) -> Option<(String, usize)> {
        let (script, _) = parse(&self.source, USUAL_NEED).ok()?;
        let mut calls = Vec::new();
        every(&script, &mut |node| {
            let Node::Expression(expression) = node else {
                return;
            };
            let start = expression.range.start;
            let (callee, position) = match &expression.kind {
                Kind::Call(callee, _, arguments) if !creates => (callee, arguments.start - 1),
                Kind::New(callee, _) if creates => (callee, start),
                _ => return,
            };
            if line_and_column(&self.source, position).0 == line {
                calls.push((&**callee, position, start));
            }
        });
        if calls.len() > 1 && !creates {
            // Several calls in a line: the text in front of the parenthesis
            // tells them apart, unless it was rewritten.
            let heads = self.heads(line, column);
            let ends = |call: &(&Expression, usize, usize)| {
                let text = &self.source[call.0.range.start..call.1];
                let text = text.rsplit('\n').next().unwrap_or_default();
                let found = heads.iter().any(|head| head.ends_with(text));
                found.then_some(text.len())
            };
            let longest = calls.iter().filter_map(ends).max()?;
            calls.retain(|call| ends(call) == Some(longest));
        }
        let mut texts = calls.iter().map(|(callee, _, start)| {
            let line = line_and_column(&self.source, *start).0;
            written(callee, &self.source).map(|text| (text, line))
        });
        let first = texts.next()??;
        texts
            .all(|other| other.as_ref() == Some(&first))
            .then_some(first)
    }

    /// What the engine has run in a line, up to a column.
    fn heads(&self, line: usize, column: usize) -> [String; 2] {
        self.run.each_ref().map(|text| {
            let line = text.split('\n').nth(line - 1).unwrap_or_default();
            line.chars().take(column - 1).collect()
        })
    }

    /// The line and column of the statement `throw` that has thrown a value.
    /// The engine names the place where the value starts, but for an error
    /// that a script has made before, it names the place where that was. `any`
    /// tells that no other statement can have thrown the value.
    pub(crate) fn thrown(&self, line: usize, column: usize, any: bool) -> Option<(usize, usize)> {
        let (script, _) = parse(&self.source, USUAL_NEED).ok()?;
        let mut places = Vec::new();
        every(&script, &mut |node| {
            if let Node::Statement(statement) = node {
                if matches!(statement.kind, Action::Throw(_)) {
                    places.push(line_and_column(&self.source, statement.range.start));
                }
            }
        });
        if let ([place], true) = (&places[..], any) {
            return Some(*place);
        }
        let heads = self.heads(line, column);
        let mut heads = heads.iter().map(|head| {
            let head = head.trim_end_matches(|c: char| c == '(' || c.is_whitespace());
            let words = head.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$');
            let words: Vec<_> = words.collect();
            let last = words.last() == Some(&"throw");
            last.then(|| words.iter().filter(|word| **word == "throw").count())
        });
        let number = heads.find_map(|number| number)?;
        places.retain(|place| place.0 == line);
        places.sort_unstable();
        // A text or a comment with this word would shift the number.
        let words = self.source.split(['\n', '\r']).nth(line - 1)?;
        let plain = words.matches("throw").count() == places.len();
        places.get(number - 1).copied().filter(|_| plain)
    }

    /// The line of a name that isn't defined, if the script has it in one line
    /// only.
    pub(crate) fn name(&self, name: &str) -> Option<usize> {
        let (script, _) = parse(&self.source, USUAL_NEED).ok()?;
        let mut lines = Vec::new();
        every(&script, &mut |node| {
            if let Node::Expression(Expression {
                kind: Kind::Name(found),
                range,
                ..
            }) = node
            {
                if found == name {
                    lines.push(line_and_column(&self.source, range.start).0);
                }
            }
        });
        lines.dedup();
        match lines[..] {
            [line] => Some(line),
            _ => None,
        }
    }
}

/// Visit all parts of a script.
fn every<'t>(script: &'t [Statement], visit: &mut dyn FnMut(Node<'t>)) {
    let mut open: Vec<_> = script.iter().map(Node::Statement).collect();
    while let Some(node) = open.pop() {
        visit(node);
        children(node, &mut |child| open.push(child));
    }
}

/// An expression as Nashorn writes it into a message: with its own spaces and
/// quotes, and `o["x"]` as `o.x`. The forms that this knows were compared.
fn written(expression: &Expression, source: &str) -> Option<String> {
    let text = |part: &Expression| written(part, source);
    let list = |items: &[Expression]| {
        let items: Option<Vec<_>> = items.iter().map(text).collect();
        items.map(|items| items.join(", "))
    };
    let is_operator = |part: &Expression| {
        !matches!(
            part.kind,
            Kind::Constant(_) | Kind::Name(_) | Kind::Member(..) | Kind::Index(..) | Kind::Call(..)
        )
    };
    let constant = matches!(expression.kind, Kind::Constant(_));
    if !constant && folded(expression).is_some() {
        return None;
    }
    Some(match &expression.kind {
        Kind::This => "this".to_owned(),
        Kind::Name(name) => name.clone(),
        Kind::Constant(value) => match value {
            Constant::Null => "null".to_owned(),
            Constant::Boolean(value) => value.to_string(),
            Constant::Text(text) => format!("\"{text}\""),
            Constant::Number(value) if f64::from(*value as i32) == *value => value.to_string(),
            Constant::Fraction(value) if value.fract() == 0.0 => return None,
            Constant::Number(value) | Constant::Fraction(value) => doubleToString(*value),
        },
        Kind::Member(object, name, _) => format!("{}.{name}", text(object)?),
        Kind::Index(object, index) => match &index.kind {
            Kind::Constant(Constant::Text(name)) if is_word(name) => {
                format!("{}.{name}", text(object)?)
            }
            _ => format!("{}[{}]", text(object)?, text(index)?),
        },
        Kind::Call(callee, arguments, _) => format!("{}({})", text(callee)?, list(arguments)?),
        Kind::Array(items) => {
            let mut inside = source[expression.range.clone()].to_owned();
            inside.retain(|c| !c.is_whitespace());
            if inside.contains(",,") || inside.contains("[,") {
                return None;
            }
            format!("[{}]", list(items)?)
        }
        Kind::Binary(operator, left, right) if !is_operator(left) && !is_operator(right) => {
            format!("{} {operator} {}", text(left)?, text(right)?)
        }
        _ => return None,
    })
}

fn is_word(name: &str) -> bool {
    let is_letter = |c: char| c.is_ascii_alphabetic() || c == '_' || c == '$';
    name.starts_with(is_letter) && name.chars().all(|c| is_letter(c) || c.is_ascii_digit())
}
