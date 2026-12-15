//! HTSJDK 5.0.0 pairs, including nullable fields and Java-compatible hashing.
#![allow(non_snake_case)]

use std::fmt;

/// An element's Java object hash and string representation. Implement this
/// trait for additional value types used in tuples. Rust's Hash implementation
/// remains available separately for native hash tables.
pub trait TupleElement {
    fn javaHashCode(&self) -> i32;
    fn fmtJava(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result;
}

impl<T: TupleElement + ?Sized> TupleElement for &T {
    fn javaHashCode(&self) -> i32 {
        T::javaHashCode(*self)
    }
    fn fmtJava(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        T::fmtJava(*self, f)
    }
}

impl<T: TupleElement> TupleElement for Option<T> {
    fn javaHashCode(&self) -> i32 {
        self.as_ref().map_or(0, T::javaHashCode)
    }
    fn fmtJava(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Some(value) => value.fmtJava(f),
            None => f.write_str("null"),
        }
    }
}

impl TupleElement for str {
    fn javaHashCode(&self) -> i32 {
        self.encode_utf16().fold(0i32, |hash, unit| {
            hash.wrapping_mul(31).wrapping_add(i32::from(unit))
        })
    }
    fn fmtJava(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self)
    }
}

impl TupleElement for String {
    fn javaHashCode(&self) -> i32 {
        self.as_str().javaHashCode()
    }
    fn fmtJava(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self)
    }
}

macro_rules! boxed_value {
    ($type:ty, $this:ident => $hash:expr) => {
        impl TupleElement for $type {
            fn javaHashCode(&$this) -> i32 {
                $hash
            }
            fn fmtJava(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(self, f)
            }
        }
    };
}

boxed_value!(i8, self => i32::from(*self));
boxed_value!(i16, self => i32::from(*self));
boxed_value!(i32, self => *self);
boxed_value!(i64, self => (*self ^ (*self >> 32)) as i32);
boxed_value!(bool, self => if *self { 1231 } else { 1237 });

/// A pair in encounter order. Use Option for either nullable Java field.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Tuple<A, B> {
    pub a: A,
    pub b: B,
}

impl<A, B> Tuple<A, B> {
    pub const fn new(a: A, b: B) -> Self {
        Self { a, b }
    }

    pub fn equals<T: ?Sized>(&self, other: &T) -> bool
    where
        Self: PartialEq<T>,
    {
        self == other
    }
}

impl<A: TupleElement, B: TupleElement> Tuple<A, B> {
    pub fn hashCode(&self) -> i32 {
        self.a
            .javaHashCode()
            .wrapping_mul(31)
            .wrapping_add(self.b.javaHashCode())
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<A: TupleElement, B: TupleElement> fmt::Display for Tuple<A, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[")?;
        self.a.fmtJava(f)?;
        f.write_str(", ")?;
        self.b.fmtJava(f)?;
        f.write_str("]")
    }
}

impl<A: TupleElement, B: TupleElement> TupleElement for Tuple<A, B> {
    fn javaHashCode(&self) -> i32 {
        self.hashCode()
    }
    fn fmtJava(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
