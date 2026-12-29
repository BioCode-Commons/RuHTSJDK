//! Operators whose operand is `a || b` and that Nashorn can calculate in two
//! ways, see `types`. The script goes on if both give the same result.

use super::{
    host::{argument, stop, type_error},
    types::is_bitwise,
};
use boa_engine::{Context, JsError, JsResult, JsValue, NativeFunction};
use boa_gc::{Finalize, Gc, GcRefCell, Trace};
use std::collections::BTreeMap;

/// How the parts of `a || b` are taken, see `types::Reading`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Taken {
    Value,
    Number,
    Integer,
}

/// A part of `a || b`, or something else in an operand, that has been
/// calculated.
#[derive(Trace, Finalize)]
struct Part {
    value: JsResult<JsValue>,
    /// Its type decides about the readings that are possible.
    typed: bool,
    /// Nobody can notice that it has been calculated.
    quiet: bool,
    /// The second reading needs it as well.
    again: bool,
}

type Parts = Gc<GcRefCell<BTreeMap<i32, Part>>>;

/// The results of an operand.
struct Operand {
    result: JsValue,
    /// The result of the other reading, if there is one.
    other: Option<JsResult<JsValue>>,
    parts: Parts,
    /// Whether the other reading is possible for any type of the other operand.
    open: bool,
}

/// The arguments are the operator, for each operand the letters of the
/// readings that are possible, and a function for each operand. An operand
/// without letters has one reading. The sign `!` behind them tells that both
/// are possible for any type of the other operand.
pub(super) fn either(_: &JsValue, values: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = |index: usize| {
        let text = argument(values, index).as_string();
        text.map_or_else(String::new, |text| text.to_std_string_lossy())
    };
    let operator = text(0);
    let left = evaluated(&argument(values, 3), &text(1), context)?;
    let right = evaluated(&argument(values, 4), &text(2), context)?;
    let result = calculate(&operator, [&left.result, &right.result], context)?;
    // Nashorn only knows in advance that something is a number or a boolean
    // value if it is one. With integers this also concerns the parts. In a
    // calculation, a variable without a value counts like a number.
    let number = |value: &JsValue| value.is_number() || value.is_boolean();
    let integer = is_bitwise(&operator);
    let possible = |operand: &Operand, beside: &Operand| {
        let parts = operand.parts.borrow();
        let fits = |part: &Part| !part.typed || part.value.as_ref().is_ok_and(number);
        let parts = || parts.values().all(fits);
        let beside = &beside.result;
        let calculates = !matches!(operator.as_str(), "<" | ">" | "<=" | ">=");
        operand.open || number(beside) || calculates && beside.is_undefined() || integer && parts()
    };
    let others = [(&left, &right), (&right, &left)]
        .map(|(operand, beside)| operand.other.as_ref().filter(|_| possible(operand, beside)));
    for (operand, other) in [&left, &right].into_iter().zip(others) {
        match other {
            Some(Ok(_))
                if operand
                    .parts
                    .borrow()
                    .values()
                    .all(|part| part.quiet || part.again) => {}
            Some(_) => return Err(doubt(&operand.result, context)),
            None => {}
        }
    }
    let [other_left, other_right] = others.map(|other| other.and_then(|other| other.as_ref().ok()));
    for (first, second, doubtful) in [
        (other_left, None, &left),
        (None, other_right, &right),
        (other_left, other_right, &right),
    ] {
        let operands = [
            first.unwrap_or(&left.result),
            second.unwrap_or(&right.result),
        ];
        match calculate(&operator, operands, context) {
            Ok(other) if JsValue::same_value(&result, &other) => {}
            Err(error) if ends(&error) => return Err(error),
            _ => return Err(doubt(&doubtful.result, context)),
        }
    }
    Ok(result)
}

/// Calculate an operand in each of its readings. The other operand can change
/// the variables of the parts, so this happens at once.
fn evaluated(function: &JsValue, readings: &str, context: &mut Context) -> JsResult<Operand> {
    let parts = Parts::default();
    let letters = readings.trim_end_matches('!');
    let open = letters.len() < readings.len();
    let mut readings = letters.chars().map(|letter| match letter {
        'V' => Taken::Value,
        'N' => Taken::Number,
        _ => Taken::Integer,
    });
    let mut read = |taken, again| {
        let part = NativeFunction::from_copy_closure_with_captures(
            move |_, values, parts, context| part(values, (taken, again), parts, context),
            parts.clone(),
        );
        let part = part.to_js_function(context.realm()).into();
        call(function, &[part], context)
    };
    let result = read(readings.next().unwrap_or(Taken::Value), false);
    let other = match &result {
        Err(error) if ends(error) => None,
        _ => readings.next().map(|taken| read(taken, true)),
    };
    // The engine can't go on after such an error.
    if let Some(Err(error)) = &other {
        if ends(error) {
            return Err(error.clone());
        }
    }
    let result = match (result, &other) {
        // The script could catch an exception that only one reading throws.
        (Err(error), Some(other)) if other.as_ref().err() != Some(&error) => {
            return Err(doubt(&last(&parts), context));
        }
        (result, _) => result?,
    };
    Ok(Operand {
        result,
        other,
        parts,
        open,
    })
}

/// Whether an error ends the script in any case.
fn ends(error: &JsError) -> bool {
    error.as_engine().is_some()
}

/// The last part that has a value.
fn last(parts: &Parts) -> JsValue {
    let parts = parts.borrow();
    let mut values = parts
        .values()
        .rev()
        .filter_map(|part| part.value.as_ref().ok());
    values.next().cloned().unwrap_or_default()
}

fn call(function: &JsValue, values: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let function = function
        .as_callable()
        .ok_or_else(|| type_error("An operand isn't a function"))?;
    function.call(&JsValue::undefined(), values, context)
}

/// The value of a part. The first reading calculates it. The other one, `again`,
/// takes the same value, or calculates one if nobody notices that and nothing
/// has changed in the meantime. The arguments are the number of the part, a
/// function that calculates it, whether nobody notices a call, and a word:
/// `number` if it is a number in any case, or `same` if no reading converts it.
fn part(
    values: &[JsValue],
    (taken, again): (Taken, bool),
    parts: &Parts,
    context: &mut Context,
) -> JsResult<JsValue> {
    let number = argument(values, 0).to_i32(context)?;
    let quiet = argument(values, 2).to_boolean();
    let kind = argument(values, 3).to_string(context)?;
    let [is_number, is_same] = ["number", "same"].map(|word| kind == word);
    let known = parts
        .borrow_mut()
        .get_mut(&number)
        .filter(|_| again)
        .map(|part| {
            part.again = true;
            part.value.clone()
        });
    let value = match known {
        Some(value) => value?,
        None if !again => {
            let value = call(&argument(values, 1), &[], context);
            let part = Part {
                value: value.clone(),
                typed: !is_same,
                quiet,
                again: false,
            };
            parts.borrow_mut().insert(number, part);
            value?
        }
        // The first reading skipped this part. The numbers have the order of the
        // source, so a part with a greater one ran too early for it.
        None if quiet && parts.borrow().range(number..).all(|(_, part)| part.quiet) => {
            call(&argument(values, 1), &[], context)?
        }
        // The result is only a doubt if this reading is possible.
        None => return Err(type_error("A part has no value in this reading")),
    };
    Ok(match taken {
        _ if is_same => value,
        Taken::Value if !is_number => value,
        Taken::Value | Taken::Number => value.to_number(context)?.into(),
        Taken::Integer => value.to_i32(context)?.into(),
    })
}

/// The second operand of `%`. The sign of the result doesn't depend on it, and
/// the engine panics at `-2147483648 % -1`.
pub(super) fn divisor(value: &JsValue) -> JsValue {
    if value.as_number() == Some(-1.0) {
        1.into()
    } else {
        value.clone()
    }
}

fn calculate(
    operator: &str,
    [left, right]: [&JsValue; 2],
    context: &mut Context,
) -> JsResult<JsValue> {
    Ok(match operator {
        "<" => left.lt(right, context)?.into(),
        ">" => left.gt(right, context)?.into(),
        "<=" => left.le(right, context)?.into(),
        ">=" => left.ge(right, context)?.into(),
        "-" => left.sub(right, context)?,
        "*" => left.mul(right, context)?,
        "/" => left.div(right, context)?,
        "%" => left.rem(&divisor(right), context)?,
        "&" => left.bitand(right, context)?,
        "|" => left.bitor(right, context)?,
        "^" => left.bitxor(right, context)?,
        "<<" => left.shl(right, context)?,
        ">>" => left.shr(right, context)?,
        ">>>" => left.ushr(right, context)?,
        _ => return Err(type_error(format!("Unknown operator {operator}"))),
    })
}

fn doubt(value: &JsValue, context: &mut Context) -> JsError {
    let text = match value.to_string(context) {
        Ok(text) => text.to_std_string_lossy(),
        Err(error) => return error,
    };
    stop(format!(
        "An operator needs a number but gets the result of && or || with the value {text}. \
         Nashorn can take that value for 0 or for true. \
         Write such a condition with the operator ?: instead."
    ))
}
