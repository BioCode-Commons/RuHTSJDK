//! What Java programs observe of the Java SE 17 class library where its documentation leaves the result open: which of
//! two equal keys a collection keeps, the order in which it hands out ties, what a sort leaves behind when a
//! comparison fails. A port of a Java program needs these answers wherever they reach the program's output.
//!
//! Each module is one unit of a clean-room rewrite. Its author worked from the public documentation and from the
//! answers of a running JVM (Temurin 17, Linux x86-64) to test programs, without the source or the class files of
//! OpenJDK. `docs/` has the rules of each unit and says what was compared with the JVM. See README.md.
#![forbid(unsafe_code)]

// The files of the units stay as their authors delivered them, so rustfmt leaves them alone.
#[rustfmt::skip]
pub mod concurrent_hash_map;
#[rustfmt::skip]
pub mod decimal;
#[rustfmt::skip]
pub mod double_sum;
#[rustfmt::skip]
pub mod hash_map;
#[rustfmt::skip]
pub mod math;
#[rustfmt::skip]
pub mod object_sort;
#[rustfmt::skip]
pub mod parallel_sort;
#[rustfmt::skip]
pub mod priority_queue;
#[rustfmt::skip]
pub mod regex;
#[rustfmt::skip]
pub mod sorted_collections;
#[rustfmt::skip]
pub mod stream_buffering;
#[rustfmt::skip]
pub mod temp_file_name;
#[rustfmt::skip]
pub mod zone_names;
