//! Decimal text of `double` and `float` values as in Java 17. The conversions are those of
//! `java_behavior::decimal`.
#![allow(non_snake_case)]

use java_behavior::decimal::{
    double_to_string, float_to_string, format_double, write_double, write_float, Flags, FormatSpec,
};
use std::{fmt, str::from_utf8};

/// `Double.toString`
pub(crate) fn doubleToString(value: f64) -> String {
    let mut text = String::new();
    double_to_string(value, &mut text);
    text
}

/// `Float.toString`
pub(crate) fn floatToString(value: f32) -> String {
    let mut text = String::new();
    float_to_string(value, &mut text);
    text
}

/// Write `Double.toString(value)`.
pub(crate) fn writeDouble(out: &mut impl fmt::Write, value: f64) -> fmt::Result {
    let mut text = [0; 32];
    let length = write_double(value, &mut text);
    out.write_str(from_utf8(&text[..length]).expect("ASCII"))
}

/// Write `Float.toString(value)`.
pub(crate) fn writeFloat(out: &mut impl fmt::Write, value: f32) -> fmt::Result {
    let mut text = [0; 32];
    let length = write_float(value, &mut text);
    out.write_str(from_utf8(&text[..length]).expect("ASCII"))
}

/// `String.format` with `%.nf`
pub(crate) fn formatFixed(value: f64, places: u32) -> String {
    formatted(b'f', value, places)
}

/// `String.format` with `%.ne`
pub(crate) fn formatScientific(value: f64, places: u32) -> String {
    formatted(b'e', value, places)
}

fn formatted(conversion: u8, value: f64, places: u32) -> String {
    let format = FormatSpec {
        conversion,
        precision: Some(places),
        width: None,
        flags: Flags::default(),
    };
    let mut text = String::new();
    format_double(&format, value, &mut text).expect("a conversion without flags is valid");
    text
}
