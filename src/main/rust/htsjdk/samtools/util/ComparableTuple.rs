//! Lexicographic ordering of non-null HTSJDK tuple components.
#![allow(non_snake_case)]

use super::{Tuple, TupleElement};
use std::{cmp::Ordering, fmt};

/// Preserve Java's full comparison result. Some Java types return the
/// difference between unequal values, while Integer and Long return its sign.
pub trait JavaComparable: Eq {
    fn javaCompareTo(&self, other: &Self) -> i32;
}

impl<T: JavaComparable + ?Sized> JavaComparable for &T {
    fn javaCompareTo(&self, other: &Self) -> i32 {
        T::javaCompareTo(*self, *other)
    }
}

impl JavaComparable for str {
    fn javaCompareTo(&self, other: &Self) -> i32 {
        // Up to the first different byte the strings are equal. If both bytes there are
        // ASCII, they are whole characters and the first different UTF-16 units.
        let (left, right) = (self.as_bytes(), other.as_bytes());
        match left.iter().zip(right).find(|(a, b)| a != b) {
            Some((a, b)) if (a | b).is_ascii() => return i32::from(*a) - i32::from(*b),
            None if left.len() == right.len() => return 0,
            _ => {}
        }
        for (left, right) in self.encode_utf16().zip(other.encode_utf16()) {
            if left != right {
                return i32::from(left) - i32::from(right);
            }
        }
        (self.encode_utf16().count() as i32).wrapping_sub(other.encode_utf16().count() as i32)
    }
}

impl JavaComparable for String {
    fn javaCompareTo(&self, other: &Self) -> i32 {
        self.as_str().javaCompareTo(other)
    }
}

impl JavaComparable for i8 {
    fn javaCompareTo(&self, other: &Self) -> i32 {
        i32::from(*self) - i32::from(*other)
    }
}

impl JavaComparable for i16 {
    fn javaCompareTo(&self, other: &Self) -> i32 {
        i32::from(*self) - i32::from(*other)
    }
}

impl JavaComparable for i32 {
    fn javaCompareTo(&self, other: &Self) -> i32 {
        self.cmp(other) as i32
    }
}

impl JavaComparable for i64 {
    fn javaCompareTo(&self, other: &Self) -> i32 {
        self.cmp(other) as i32
    }
}

impl JavaComparable for bool {
    fn javaCompareTo(&self, other: &Self) -> i32 {
        self.cmp(other) as i32
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ComparableTuple<A: JavaComparable, B: JavaComparable> {
    pub a: A,
    pub b: B,
}

impl<A: JavaComparable, B: JavaComparable> ComparableTuple<A, B> {
    /// Non-null components satisfy the constructor's precondition by type.
    pub const fn new(a: A, b: B) -> Self {
        Self { a, b }
    }

    /// Checked Java constructor when a component may be null.
    pub fn fromOptional(a: Option<A>, b: Option<B>) -> Result<Self, String> {
        match (a, b) {
            (Some(a), Some(b)) => Ok(Self::new(a, b)),
            _ => Err("ComparableTuple's behavior is undefined when containing a null.".into()),
        }
    }

    pub fn compareTo(&self, other: &Self) -> i32 {
        let first = self.a.javaCompareTo(&other.a);
        if first == 0 {
            self.b.javaCompareTo(&other.b)
        } else {
            first
        }
    }

    pub fn equals<T: ?Sized>(&self, other: &T) -> bool
    where
        Self: PartialEq<T>,
    {
        self == other
    }
}

// Tuple.equals checks the exact runtime class before comparing the fields.
impl<A: JavaComparable, B: JavaComparable> PartialEq<Tuple<A, B>> for ComparableTuple<A, B> {
    fn eq(&self, _: &Tuple<A, B>) -> bool {
        false
    }
}

impl<A: JavaComparable, B: JavaComparable> PartialEq<ComparableTuple<A, B>> for Tuple<A, B> {
    fn eq(&self, _: &ComparableTuple<A, B>) -> bool {
        false
    }
}

impl<A: JavaComparable, B: JavaComparable> Ord for ComparableTuple<A, B> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.compareTo(other).cmp(&0)
    }
}

impl<A: JavaComparable, B: JavaComparable> PartialOrd for ComparableTuple<A, B> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<A: JavaComparable, B: JavaComparable> JavaComparable for ComparableTuple<A, B> {
    fn javaCompareTo(&self, other: &Self) -> i32 {
        self.compareTo(other)
    }
}

impl<A: JavaComparable + TupleElement, B: JavaComparable + TupleElement> ComparableTuple<A, B> {
    pub fn hashCode(&self) -> i32 {
        Tuple::new(&self.a, &self.b).hashCode()
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<A: JavaComparable + TupleElement, B: JavaComparable + TupleElement> fmt::Display
    for ComparableTuple<A, B>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Tuple::new(&self.a, &self.b), f)
    }
}

impl<A: JavaComparable + TupleElement, B: JavaComparable + TupleElement> TupleElement
    for ComparableTuple<A, B>
{
    fn javaHashCode(&self) -> i32 {
        self.hashCode()
    }
    fn fmtJava(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
