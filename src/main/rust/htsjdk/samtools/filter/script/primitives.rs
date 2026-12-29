//! Methods of java.lang.String, Number and Boolean on the primitive values of
//! a script. Nashorn offers them next to the methods of ECMAScript, which
//! take precedence where both define a name, except for replaceAll.

use super::host::{
    argument, define, define_getter, java_array, java_type, type_error, type_name, Argument, Bytes,
    Character, Exception, IntoScript, Raw, Text,
};
use crate::htsjdk::samtools::util::{JavaComparable, TupleElement};
use boa_engine::{js_string, Context, JsResult, JsString, JsValue, Source};

fn text(this: &JsValue, context: &mut Context) -> JsResult<String> {
    Ok(this.to_string(context)?.to_std_string_lossy())
}
/// A string argument where Java dereferences the value.
fn required(values: &[JsValue], index: usize, context: &mut Context) -> JsResult<String> {
    match Text::read(&argument(values, index), context)?.0 {
        Some(text) => Ok(text),
        None => Err(Exception::without_message("java.lang.NullPointerException").throw(context)),
    }
}

const STRING: &[(&str, Raw)] = &[
    ("equals", |this, values, _| {
        let other = argument(values, 0);
        Ok((other.is_string() && this.strict_equals(&other)).into())
    }),
    ("equalsIgnoreCase", |this, values, context| {
        let other = Text::read(&argument(values, 0), context)?.0;
        let this = text(this, context)?;
        Ok(other
            .is_some_and(|other| fold_case(&this) == fold_case(&other))
            .into())
    }),
    ("contains", |this, values, context| {
        let part = required(values, 0, context)?;
        Ok(text(this, context)?.contains(&part).into())
    }),
    ("contentEquals", |this, values, context| {
        let other = required(values, 0, context)?;
        Ok((text(this, context)? == other).into())
    }),
    ("isEmpty", |this, _, context| {
        Ok(this.to_string(context)?.is_empty().into())
    }),
    ("isBlank", |this, _, context| {
        Ok(text(this, context)?.chars().all(char::is_whitespace).into())
    }),
    ("hashCode", |this, _, context| {
        Ok(text(this, context)?.as_str().javaHashCode().into())
    }),
    ("compareTo", |this, values, context| {
        let other = required(values, 0, context)?;
        Ok(text(this, context)?.javaCompareTo(&other).into())
    }),
    ("compareToIgnoreCase", |this, values, context| {
        let other = fold_case(&required(values, 0, context)?);
        Ok(fold_case(&text(this, context)?)
            .javaCompareTo(&other)
            .into())
    }),
    ("getBytes", |this, _, context| {
        let text = text(this, context)?;
        Bytes(text.as_bytes()).into_script(context)
    }),
    ("toCharArray", |this, _, context| {
        let text = this.to_string(context)?;
        let units = text
            .iter()
            .map(|unit| Character(unit).into_script(context))
            .collect::<JsResult<Vec<_>>>()?;
        Ok(java_array("[C", units.into_iter(), context)?.into())
    }),
    ("chars", |this, _, context| {
        let text = this.to_string(context)?;
        let units = text.iter().map(|unit| i32::from(unit).into()).collect();
        super::stream::stream(units, context)
    }),
    ("intern", |this, _, context| {
        Ok(this.to_string(context)?.into())
    }),
    ("strip", |this, _, context| {
        text(this, context)?.trim().into_script(context)
    }),
    ("stripLeading", |this, _, context| {
        text(this, context)?.trim_start().into_script(context)
    }),
    ("stripTrailing", |this, _, context| {
        text(this, context)?.trim_end().into_script(context)
    }),
    ("subSequence", |this, values, context| {
        let text = this.to_string(context)?;
        let from = i32::read(&argument(values, 0), context)?;
        let to = i32::read(&argument(values, 1), context)?;
        if from < 0 || to < from || to as usize > text.len() {
            return Err(Exception::new(
                "java.lang.StringIndexOutOfBoundsException",
                format!("begin {from}, end {to}, length {}", text.len()),
            )
            .throw(context));
        }
        Ok(text.slice(from as usize, to as usize).into())
    }),
    ("regionMatches", |this, values, context| {
        let ignore_case = values.len() == 5 && argument(values, 0).to_boolean();
        let values = if values.len() == 5 {
            &values[1..]
        } else {
            values
        };
        let start = i32::read(&argument(values, 0), context)?;
        let other = argument(values, 1).to_string(context)?;
        let offset = i32::read(&argument(values, 2), context)?;
        let length = i32::read(&argument(values, 3), context)?;
        let this = this.to_string(context)?;
        let part = |text: &JsString, from: i32| -> Option<String> {
            let to = i64::from(from) + i64::from(length);
            if from < 0 || to > text.len() as i64 {
                return None;
            }
            Some(if length <= 0 {
                String::new()
            } else {
                text.slice(from as usize, to as usize).to_std_string_lossy()
            })
        };
        Ok(match (part(&this, start), part(&other, offset)) {
            (Some(a), Some(b)) if ignore_case => fold_case(&a) == fold_case(&b),
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
        .into())
    }),
    ("codePointCount", |this, values, context| {
        let text = this.to_string(context)?;
        let from = i32::read(&argument(values, 0), context)?;
        let to = i32::read(&argument(values, 1), context)?;
        if from < 0 || to < from || to as usize > text.len() {
            return Err(
                Exception::without_message("java.lang.IndexOutOfBoundsException").throw(context),
            );
        }
        let part = text.slice(from as usize, to as usize);
        Ok((part.code_points().count() as i32).into())
    }),
    (super::source::LENGTH, |this, _, context| {
        Ok((this.to_string(context)?.len() as i32).into())
    }),
    // Annex B of ECMAScript, which every browser and Nashorn support.
    ("substr", |this, values, context| {
        let text = this.to_string(context)?;
        let size = text.len() as f64;
        let start = argument(values, 0).to_number(context)?;
        let start = if start.is_nan() { 0.0 } else { start.trunc() };
        let start = if start < 0.0 {
            (size + start).max(0.0)
        } else {
            start.min(size)
        };
        let length = argument(values, 1);
        let length = if length.is_undefined() {
            size - start
        } else {
            let length = length.to_number(context)?;
            (if length.is_nan() { 0.0 } else { length.trunc() }).clamp(0.0, size - start)
        };
        Ok(text.slice(start as usize, (start + length) as usize).into())
    }),
];

/// Properties of java.lang.String that follow from its getters.
const STRING_PROPERTIES: &[(&str, &str)] = &[("empty", "isEmpty"), ("bytes", "getBytes")];

const NUMBER: &[(&str, Raw)] = &[
    ("intValue", |this, _, context| {
        Ok((this.to_number(context)? as i32).into())
    }),
    ("longValue", |this, _, context| {
        (this.to_number(context)? as i64).into_script(context)
    }),
    ("shortValue", |this, _, context| {
        Ok(i32::from(this.to_number(context)? as i32 as i16).into())
    }),
    ("byteValue", |this, _, context| {
        Ok(i32::from(this.to_number(context)? as i32 as i8).into())
    }),
    ("doubleValue", |this, _, context| {
        Ok(this.to_number(context)?.into())
    }),
    ("floatValue", |this, _, context| {
        Ok(f64::from(this.to_number(context)? as f32).into())
    }),
    ("isNaN", |this, _, context| {
        Ok(this.to_number(context)?.is_nan().into())
    }),
    ("isInfinite", |this, _, context| {
        Ok(this.to_number(context)?.is_infinite().into())
    }),
    ("equals", |this, values, _| {
        let other = argument(values, 0);
        Ok((other.is_number() && this.strict_equals(&other)).into())
    }),
    ("compareTo", |this, values, context| {
        let other = argument(values, 0);
        if !other.is_number() {
            return Err(Exception::cast(&other, type_name(this)).throw(context));
        }
        let other = other.to_number(context)?;
        Ok((this.to_number(context)?.total_cmp(&other) as i32).into())
    }),
    ("hashCode", |this, _, context| {
        if let Some(number) = this.as_i32() {
            return Ok(number.into());
        }
        Ok(double_hash(this.to_number(context)?).into())
    }),
];

const BOOLEAN: &[(&str, Raw)] = &[
    ("booleanValue", |this, _, _| Ok(this.clone())),
    ("equals", |this, values, _| {
        Ok(this.strict_equals(&argument(values, 0)).into())
    }),
    ("compareTo", |this, values, context| {
        let other = argument(values, 0);
        if !other.is_boolean() {
            return Err(Exception::cast(&other, "java.lang.Boolean").throw(context));
        }
        let (a, b) = (this.to_boolean(), other.to_boolean());
        Ok((i32::from(a) - i32::from(b)).into())
    }),
    ("hashCode", |this, _, _| {
        Ok(if this.to_boolean() { 1231 } else { 1237 }.into())
    }),
];

/// Object.hashCode of an element of a collection.
pub(super) fn java_hash(value: &JsValue, context: &mut Context) -> JsResult<i32> {
    if value.is_null_or_undefined() {
        return Ok(0);
    }
    let target = value.to_object(context)?;
    let Some(method) = target.get(js_string!("hashCode"), context)?.as_callable() else {
        return Err(type_error("hashCode is not a function"));
    };
    method.call(value, &[], context)?.to_i32(context)
}

/// Double.hashCode.
pub(super) fn double_hash(number: f64) -> i32 {
    let bits = number.to_bits();
    (bits ^ (bits >> 32)) as i32
}

const GET_CLASS: Raw = |this, _, context| Ok(java_type(type_name(this), context).into());

fn fold_case(text: &str) -> String {
    text.chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect()
}

/// Annex B of ECMAScript, which Nashorn supports and the engine leaves out.
const LEGACY: &str = r#"(function (global) {
    function define(object, name, value) {
        Object.defineProperty(object, name,
            { value: value, writable: true, enumerable: false, configurable: true });
    }
    define(String.prototype, "trimLeft", String.prototype.trimStart);
    define(String.prototype, "trimRight", String.prototype.trimEnd);
    define(Array.prototype, "toLocaleString", function () {
        return this.map(function (item) {
            return item === null || item === undefined ? "" : item.toLocaleString();
        }).join(",");
    });
    define(Math, "round", function round(value) {
        // Nashorn adds one half first, which can round to a whole number.
        value = +value;
        if (value === 0 || !isFinite(value) || Math.abs(value) >= 4503599627370496) return value;
        return value < 0 && value >= -0.5 ? -0 : Math.floor(value + 0.5);
    });
    define(Date.prototype, "getYear", function () { return this.getFullYear() - 1900; });
    define(Date.prototype, "toGMTString", Date.prototype.toUTCString);
    function hex(unit, size) {
        return ("0000" + unit.toString(16).toUpperCase()).slice(-size);
    }
    define(global, "escape", function (value) {
        return String(value).replace(/[^A-Za-z0-9@*_+\-./]/g, function (c) {
            var unit = c.charCodeAt(0);
            return unit < 256 ? "%" + hex(unit, 2) : "%u" + hex(unit, 4);
        });
    });
    define(global, "unescape", function (value) {
        return String(value).replace(/%u([0-9A-Fa-f]{4})|%([0-9A-Fa-f]{2})/g,
            function (all, wide, narrow) {
                return String.fromCharCode(parseInt(wide || narrow, 16));
            });
    });
})(this)"#;

pub(super) fn install_legacy(context: &mut Context) -> JsResult<()> {
    context.eval(Source::from_bytes(LEGACY))?;
    Ok(())
}

pub(super) fn install(context: &mut Context) -> JsResult<()> {
    for (class, methods) in [
        ("String", STRING),
        ("String", super::patterns::METHODS),
        ("Number", NUMBER),
        ("Boolean", BOOLEAN),
    ] {
        let prototype = context
            .global_object()
            .get(JsString::from(class), context)?
            .as_object()
            .ok_or_else(|| type_error("Missing built-in class"))?
            .get(js_string!("prototype"), context)?
            .as_object()
            .ok_or_else(|| type_error("Missing prototype"))?;
        for (name, function) in methods.iter().chain(&[("getClass", GET_CLASS)]) {
            define(&prototype, name, *function, context);
        }
    }
    let string = context.intrinsics().constructors().string().prototype();
    for (property, method) in STRING_PROPERTIES {
        let getter = string
            .get(JsString::from(*method), context)?
            .as_function()
            .ok_or_else(|| type_error("Missing method"))?;
        define_getter(&string, property, getter);
    }
    // Arrays and other objects of a script keep their own length method.
    let object = context.intrinsics().constructors().object().prototype();
    define(
        &object,
        super::source::LENGTH,
        |this, values, context| {
            let Some(method) = this
                .to_object(context)?
                .get(js_string!("length"), context)?
                .as_callable()
            else {
                return Err(type_error("length is not a function"));
            };
            method.call(this, values, context)
        },
        context,
    );
    Ok(())
}
