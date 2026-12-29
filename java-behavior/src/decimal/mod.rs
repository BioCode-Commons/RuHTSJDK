// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

//! Decimal text of floating-point numbers, character for character as Java 17 prints it.
#![forbid(unsafe_code)]

mod big;
mod decimal;
mod decimal_format;
mod formatter;
mod pattern;
mod pow10_table;
mod quick;
mod rounding;
mod shortest;
mod sink;
mod text;

pub use decimal::{Decimal, NumberFormatError, MAX_SCALE};
pub use decimal_format::{DecimalFormat, IllegalArgument};
pub use formatter::{format_double, format_float, Flags, FormatError, FormatSpec};
pub use rounding::{ArithmeticError, RoundingMode};
pub use shortest::{
    double_to_bytes, double_to_string, float_to_bytes, float_to_string, write_double, write_float, TEXT_SIZE,
};

pub use sink::TextSink;

#[cfg(test)]
mod tests;
