/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! HTSJDK argument validation preserving ownership, nullable diagnostics
//! and the distinction between string and collection error messages.
#![allow(non_snake_case)]
use std::{
    borrow::Cow,
    collections::{BTreeSet, BinaryHeap, HashSet, LinkedList, VecDeque},
    fmt,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError(Option<String>);
impl ValidationError {
    pub fn className(&self) -> &'static str {
        "java.lang.IllegalArgumentException"
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.0.as_deref()
    }
}
impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.className()))
    }
}
impl std::error::Error for ValidationError {}
type Result<T> = std::result::Result<T, ValidationError>;

/// Supported collections can be passed by value or by reference. Strings
/// retain their own default name and empty-value diagnostic.
pub trait ValidationTarget {
    const DEFAULT_NAME: &'static str = "collection";
    fn isEmpty(&self) -> bool;
    fn emptyMessage(name: &str) -> String {
        format!("{name} cannot be empty")
    }
}
impl<T: ValidationTarget + ?Sized> ValidationTarget for &T {
    const DEFAULT_NAME: &'static str = T::DEFAULT_NAME;
    fn isEmpty(&self) -> bool {
        T::isEmpty(*self)
    }
    fn emptyMessage(name: &str) -> String {
        T::emptyMessage(name)
    }
}
impl<T: ValidationTarget + ?Sized> ValidationTarget for &mut T {
    const DEFAULT_NAME: &'static str = T::DEFAULT_NAME;
    fn isEmpty(&self) -> bool {
        T::isEmpty(self)
    }
    fn emptyMessage(name: &str) -> String {
        T::emptyMessage(name)
    }
}
macro_rules! strings{
    ($($ty:ty),*)=>{$(impl ValidationTarget for $ty {
        const DEFAULT_NAME:&'static str="string";
        fn isEmpty(&self)->bool{self.is_empty()}
        fn emptyMessage(name:&str)->String{format!("The string is empty: {name}")}
    })*};
}
strings!(str, String, Cow<'_, str>);
macro_rules! collections{
    ($($ty:ty),*)=>{$(impl<T> ValidationTarget for $ty {
        fn isEmpty(&self)->bool{self.is_empty()}
    })*};
}
collections!(
    [T],
    Vec<T>,
    VecDeque<T>,
    LinkedList<T>,
    BTreeSet<T>,
    BinaryHeap<T>
);
impl<T, S> ValidationTarget for HashSet<T, S> {
    fn isEmpty(&self) -> bool {
        self.is_empty()
    }
}
impl<T, const N: usize> ValidationTarget for [T; N] {
    fn isEmpty(&self) -> bool {
        N == 0
    }
}

pub struct ValidationUtils;
impl ValidationUtils {
    pub fn nonNull<T>(object: Option<T>) -> Result<T> {
        Self::nonNullNamed(object, "object")
    }
    pub fn nonNullNamed<'a, T>(object: Option<T>, name: impl Into<Option<&'a str>>) -> Result<T> {
        Self::nonNullWithMessage(object, || {
            format!("{} cannot be null.", name.into().unwrap_or("null"))
        })
    }
    pub fn nonNullWithMessage<T, M: Into<String>>(
        object: Option<T>,
        message: impl FnOnce() -> M,
    ) -> Result<T> {
        Self::nonNullWithNullableMessage(object, || Some(message().into()))
    }
    pub fn nonNullWithNullableMessage<T>(
        object: Option<T>,
        message: impl FnOnce() -> Option<String>,
    ) -> Result<T> {
        object.ok_or_else(|| ValidationError(message()))
    }
    pub fn nonEmpty<T: ValidationTarget>(value: Option<T>) -> Result<T> {
        Self::nonEmptyNamed(value, T::DEFAULT_NAME)
    }
    pub fn nonEmptyNamed<'a, T: ValidationTarget>(
        value: Option<T>,
        name: impl Into<Option<&'a str>>,
    ) -> Result<T> {
        let name = name.into().unwrap_or("null");
        let value = Self::nonNullNamed(value, name)?;
        if value.isEmpty() {
            return Err(ValidationError(Some(T::emptyMessage(name))));
        }
        Ok(value)
    }
    pub fn isNonEmpty<T: ValidationTarget>(collection: Option<T>) -> bool {
        collection.is_some_and(|value| !value.isEmpty())
    }
    pub fn validateArg(condition: bool, message: impl Into<String>) -> Result<()> {
        Self::validateArgWithMessage(condition, || message)
    }
    pub fn validateArgNullable(condition: bool, message: Option<&str>) -> Result<()> {
        Self::validateArgWithNullableMessage(condition, || message.map(str::to_owned))
    }
    pub fn validateArgWithMessage<M: Into<String>>(
        condition: bool,
        message: impl FnOnce() -> M,
    ) -> Result<()> {
        Self::validateArgWithNullableMessage(condition, || Some(message().into()))
    }
    pub fn validateArgWithNullableMessage(
        condition: bool,
        message: impl FnOnce() -> Option<String>,
    ) -> Result<()> {
        if condition {
            Ok(())
        } else {
            Err(ValidationError(message()))
        }
    }
}
