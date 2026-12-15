/*
 * Copyright (c) 2019 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Canonical Huffman parameters. The reference checks the presence of
//! the two lists, but its boxed size predicates do not reject empty lists
//! or different lengths. Preserve those inputs until the generator runs.
#![allow(non_snake_case)]
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HuffmanParams<T> {
    symbols: Vec<T>,
    lengths: Vec<i32>,
}
impl<T> HuffmanParams<T> {
    pub fn new(symbols: impl Into<Vec<T>>, lengths: impl Into<Vec<i32>>) -> Self {
        Self {
            symbols: symbols.into(),
            lengths: lengths.into(),
        }
    }
    pub fn newNullable(symbols: Option<Vec<T>>, lengths: Option<Vec<i32>>) -> Result<Self, String> {
        Ok(Self::new(
            symbols.ok_or("requires non-null symbols cannot be null.")?,
            lengths.ok_or("requires non-null codeWordLengths cannot be null.")?,
        ))
    }
    pub fn getSymbols(&self) -> &[T] {
        &self.symbols
    }
    pub fn getCodeWordLengths(&self) -> &[i32] {
        &self.lengths
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool
    where
        T: PartialEq + 'a,
    {
        other.into().is_some_and(|v| v == self)
    }
    pub fn hashCode(&self) -> i32
    where
        T: Copy + Into<i32>,
    {
        fn hash<T: Copy + Into<i32>>(items: &[T]) -> i32 {
            items
                .iter()
                .fold(1i32, |h, &n| h.wrapping_mul(31).wrapping_add(n.into()))
        }
        hash(&self.symbols)
            .wrapping_mul(31)
            .wrapping_add(hash(&self.lengths))
    }
    pub fn toString(&self) -> String
    where
        T: fmt::Display,
    {
        self.to_string()
    }
}
impl<T: fmt::Display> fmt::Display for HuffmanParams<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn fields<T: fmt::Display>(f: &mut fmt::Formatter<'_>, items: &[T]) -> fmt::Result {
            for (i, item) in items.iter().enumerate() {
                if i != 0 {
                    f.write_str(";")?;
                }
                item.fmt(f)?;
            }
            Ok(())
        }
        f.write_str("Symbols: ")?;
        fields(f, &self.symbols)?;
        f.write_str(" BitLengths ")?;
        fields(f, &self.lengths)
    }
}
