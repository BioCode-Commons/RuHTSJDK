// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

mod parse;
mod plan;
mod program;
mod property;
pub mod regex;
mod unicode;
pub use regex::{Failure, Pattern, Spans};
mod chars;
mod edges;
mod input;
mod measure;
mod replace;
mod search;
mod straight;
