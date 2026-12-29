//! What Nashorn calculates before a script runs. It replaces an operator
//! between constants by its result, and an expression with such an operator
//! counts as a constant. The rules here were found by running scripts.

use super::{
    names::is_true,
    syntax::{Constant, Expression, Kind},
    types::is_bitwise,
};
use boa_engine::{JsString, JsValue};

/// The kind of a value that comes from constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sort {
    Number,
    Boolean,
    Text,
    Null,
    /// A regular expression.
    Object,
}

/// The result of a calculation with constants.
pub(super) enum Folded {
    Integer(i32),
    /// Any other number, or an integral one that comes from such a number or
    /// from a text.
    Double(f64),
    Boolean(bool),
    Text(String),
    Null,
    /// A regular expression.
    Object,
}

impl Folded {
    fn of(value: &Constant) -> Self {
        match value {
            Constant::Null => Self::Null,
            Constant::Boolean(value) => Self::Boolean(*value),
            Constant::Number(value) => Self::narrow(*value),
            Constant::Fraction(value) => Self::Double(*value),
            Constant::Text(text) => Self::Text(text.clone()),
        }
    }

    /// The result of a calculation with integers.
    fn narrow(number: f64) -> Self {
        let integer = number as i32;
        if f64::from(integer).to_bits() == number.to_bits() {
            Self::Integer(integer)
        } else {
            Self::Double(number)
        }
    }

    fn number(&self) -> f64 {
        match self {
            Self::Integer(value) => f64::from(*value),
            Self::Double(value) => *value,
            Self::Boolean(value) => f64::from(u8::from(*value)),
            Self::Text(text) => JsString::from(text.as_str()).to_number(),
            Self::Null => 0.0,
            Self::Object => f64::NAN,
        }
    }

    /// The lower 32 bits of the number.
    fn integer(&self) -> i32 {
        let number = self.number();
        if number.is_finite() {
            (number % 4_294_967_296.0) as i64 as i32
        } else {
            0
        }
    }

    fn is_true(&self) -> bool {
        match self {
            Self::Text(text) => !text.is_empty(),
            Self::Object => true,
            _ => {
                let number = self.number();
                number != 0.0 && !number.is_nan()
            }
        }
    }

    fn is_whole(&self) -> bool {
        matches!(self, Self::Integer(_) | Self::Boolean(_))
    }

    fn unary(self, operator: &str) -> Option<Self> {
        let sign = match operator {
            "!" => return Some(Self::Boolean(!self.is_true())),
            "~" => return Some(Self::Integer(!self.integer())),
            "+" => 1.0,
            "-" => -1.0,
            _ => return None,
        };
        let number = self.number() * sign;
        Some(if self.is_whole() {
            Self::narrow(number)
        } else {
            Self::Double(number)
        })
    }

    fn binary(self, operator: &str, other: Self) -> Option<Self> {
        if operator == "+" {
            return self.sum(other);
        }
        if let Some(truth) = self.compared(operator, &other) {
            return Some(Self::Boolean(truth));
        }
        if is_bitwise(operator) {
            let (left, right) = (self.integer(), other.integer());
            return Some(match operator {
                "&" => Self::Integer(left & right),
                "|" => Self::Integer(left | right),
                "^" => Self::Integer(left ^ right),
                "<<" => Self::Integer(left.wrapping_shl(right as u32)),
                ">>" => Self::Integer(left.wrapping_shr(right as u32)),
                _ => Self::narrow(f64::from((left as u32).wrapping_shr(right as u32))),
            });
        }
        let (left, right) = (self.number(), other.number());
        let number = match operator {
            "-" => left - right,
            "*" => left * right,
            "/" => left / right,
            "%" => left % right,
            _ => return None,
        };
        let integer = matches!(
            (&self, &other),
            (Self::Integer(_), _) | (_, Self::Integer(_))
        );
        Some(if integer && self.is_whole() && other.is_whole() {
            Self::narrow(number)
        } else {
            Self::Double(number)
        })
    }

    fn sum(self, other: Self) -> Option<Self> {
        let number = self.number() + other.number();
        match (self, other) {
            (Self::Text(text), Self::Text(other)) => Some(Self::Text(text + &other)),
            (Self::Text(text), other @ (Self::Integer(_) | Self::Double(_))) => {
                let other = JsValue::from(other.number()).display().to_string();
                Some(Self::Text(text + &other))
            }
            (one, Self::Integer(_)) if one.is_whole() => Some(Self::narrow(number)),
            (
                Self::Integer(_) | Self::Double(_) | Self::Boolean(_) | Self::Null,
                Self::Integer(_) | Self::Double(_),
            ) => Some(Self::Double(number)),
            _ => None,
        }
    }

    /// The result of a comparison. `None` for other operators.
    fn compared(&self, operator: &str, other: &Self) -> Option<bool> {
        if let "!=" | "!==" = operator {
            return self
                .compared(&operator.replacen('!', "=", 1), other)
                .map(|same| !same);
        }
        let (left, right) = (self.number(), other.number());
        Some(match (operator, self, other) {
            ("==" | "===", Self::Text(one), Self::Text(other)) => one == other,
            ("==" | "===", Self::Object, _) | ("==" | "===", _, Self::Object) => false,
            ("==" | "===", Self::Null, _) | ("==" | "===", _, Self::Null) => {
                matches!((self, other), (Self::Null, Self::Null))
            }
            ("===", Self::Text(_), _) | ("===", _, Self::Text(_)) => false,
            ("===", ..) => {
                let truths = [self, other].map(|value| matches!(value, Self::Boolean(_)));
                truths[0] == truths[1] && left == right
            }
            ("==", ..) => left == right,
            ("<", Self::Text(one), Self::Text(other)) => {
                one.encode_utf16().lt(other.encode_utf16())
            }
            (">=", Self::Text(_), Self::Text(_)) => !self.compared("<", other)?,
            (">" | "<=", Self::Text(_), Self::Text(_)) => {
                other.compared("<", self)? == (operator == ">")
            }
            ("<", ..) => left < right,
            (">", ..) => left > right,
            ("<=", ..) => left <= right,
            (">=", ..) => left >= right,
            _ => return None,
        })
    }
}

/// The kind of value that Nashorn finds for an expression before the script
/// runs. `None` for one that isn't a constant. The parser asks for this at every
/// expression, and those inside of it know their answer by then.
pub(super) fn sort(kind: &Kind) -> Option<Sort> {
    Some(match kind {
        Kind::Constant(value) => match value {
            Constant::Null => Sort::Null,
            Constant::Boolean(_) => Sort::Boolean,
            Constant::Number(_) | Constant::Fraction(_) => Sort::Number,
            Constant::Text(_) => Sort::Text,
        },
        Kind::Regex { .. } => Sort::Object,
        Kind::Unary(operator, operand) => {
            operand.sort?;
            match *operator {
                "!" => Sort::Boolean,
                "~" | "+" | "-" => Sort::Number,
                _ => return None,
            }
        }
        // Nashorn leaves `1 + "a"`, `1 + null` and `1 + true` to the time when
        // the script runs, but not `"a" + 1`, `null + 1` and `true + 1`.
        Kind::Binary("+", left, right) => match (left.sort?, right.sort?) {
            (Sort::Text, Sort::Text | Sort::Number) => Sort::Text,
            (Sort::Number | Sort::Boolean | Sort::Null, Sort::Number) => Sort::Number,
            _ => return None,
        },
        Kind::Binary(operator, left, right) => {
            left.sort.and(right.sort)?;
            match *operator {
                "-" | "*" | "/" | "%" => Sort::Number,
                "<" | ">" | "<=" | ">=" | "==" | "!=" | "===" | "!==" => Sort::Boolean,
                operator if is_bitwise(operator) => Sort::Number,
                _ => return None,
            }
        }
        Kind::Conditional(parts) => return taken(parts)?.sort,
        _ => return None,
    })
}

/// The value of a constant, or of a calculation that only uses constants.
/// `None` for any other expression.
pub(super) fn folded(value: &Expression) -> Option<Folded> {
    value.sort?;
    match &value.kind {
        Kind::Constant(value) => Some(Folded::of(value)),
        Kind::Regex { .. } => Some(Folded::Object),
        Kind::Unary(operator, operand) => folded(operand)?.unary(operator),
        Kind::Binary(operator, left, right) => folded(left)?.binary(operator, folded(right)?),
        Kind::Conditional(parts) => taken(parts).and_then(folded),
        _ => None,
    }
}

pub(super) fn is_literal(value: &Expression) -> bool {
    value.sort.is_some()
}

/// Whether a constant is true. `None` for anything else.
pub(super) fn truth(value: &Expression) -> Option<bool> {
    match &value.kind {
        Kind::Constant(value) => Some(is_true(value)),
        Kind::Regex { .. } => None,
        _ => folded(value).map(|value| value.is_true()),
    }
}

/// The part of `a ? b : c` that Nashorn keeps if `a` is a constant.
pub(super) fn taken(parts: &[Expression; 3]) -> Option<&Expression> {
    let [test, yes, no] = parts;
    truth(test).map(|truth| if truth { yes } else { no })
}

#[cfg(test)]
mod tests {
    use super::super::syntax::{parse, Action, USUAL_NEED};
    use super::*;

    const OPERATORS: &str = "+ - * / % & | ^ << >> >>> < > <= >= == != === !== && || in instanceof";

    /// The parser only looks at the kinds, and the value comes later.
    #[test]
    fn a_kind_and_a_value_belong_together() {
        let constants = ["1", "0.5", "\"a\"", "\"2\"", "null", "true", "/a/"];
        let mut expressions: Vec<_> = constants.map(str::to_owned).into();
        for left in constants {
            expressions.extend(["!", "~", "+", "-", "void "].map(|sign| format!("{sign}{left}")));
            for right in constants {
                expressions.push(format!("{left} ? {right} : 1"));
                expressions.extend(
                    OPERATORS
                        .split(' ')
                        .map(|operator| format!("({left} {operator} {right})")),
                );
            }
        }
        for source in expressions {
            let (script, _) = parse(&source, USUAL_NEED).unwrap();
            let Action::Expression(value) = &script[0].kind else {
                panic!("{source}");
            };
            let found = folded(value).map(|value| match value {
                Folded::Integer(_) | Folded::Double(_) => Sort::Number,
                Folded::Boolean(_) => Sort::Boolean,
                Folded::Text(_) => Sort::Text,
                Folded::Null => Sort::Null,
                Folded::Object => Sort::Object,
            });
            assert_eq!(value.sort, found, "{source}");
        }
    }
}
