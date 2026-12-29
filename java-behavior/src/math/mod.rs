// Clean-room unit 01: elementary functions of java.lang.Math.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/math.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 01.

//! Elementary functions for results that are to equal those of `java.lang.Math` of the reference JVM (Temurin 17, x86-64).
//!
//! `log1p` and `expm1` are fdlibm 5.3 and gave the JVM's bits in every test. `log10`, `log`, `pow` and `exp` are correctly
//! rounded; the JVM's results are so in all but a small share of the cases, which REPORT.md states per function and range.
//! Rule and experiment numbers in the comments refer to MODEL.md.
#![forbid(unsafe_code)]

mod fdlibm;
mod logs;
mod pow;
mod quick;
mod round;
mod tables;
mod wide;

#[cfg(test)]
mod tests;

pub use fdlibm::{expm1, log1p};
pub use logs::{log, log10};
pub use pow::{exp, pow};
