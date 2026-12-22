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

//! Metrics compared and hashed using their formatted, on-disk values.
//! Rust callers supply the runtime class name and public fields in declaration
//! order, reproducing the field list that Java obtains by reflection.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::util::{FormatUtil, FormatValue, TupleElement};
use std::fmt;

#[derive(Clone, Debug)]
pub struct MetricField {
    pub name: String,
    pub value: FormatValue,
}

impl MetricField {
    pub fn new(name: impl Into<String>, value: impl Into<FormatValue>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct MetricBase {
    class_name: String,
    fields: Vec<MetricField>,
    // Each superclass's first field in the flattened getFields() order.
    inherited: Vec<(usize, String)>,
    formatter: FormatUtil,
}
impl Default for MetricBase {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricBase {
    pub fn new() -> Self {
        Self::withFields("htsjdk.samtools.metrics.MetricBase", [])
    }
    pub fn withFields(
        class_name: impl Into<String>,
        fields: impl IntoIterator<Item = MetricField>,
    ) -> Self {
        Self {
            class_name: class_name.into(),
            fields: fields.into_iter().collect(),
            inherited: Vec::new(),
            formatter: FormatUtil::new(),
        }
    }
    /// Build a subclass row from its own declared fields and the values of
    /// its superclass fields. Use this even for a subclass with no new fields.
    /// The declaration is needed to distinguish inherited and hidden names
    /// when a metrics file contains rows of different runtime classes.
    pub fn withInheritedFields(
        class_name: impl Into<String>,
        declared: impl IntoIterator<Item = MetricField>,
        parent: Self,
    ) -> Self {
        let mut row = Self::withFields(class_name, declared);
        let offset = row.fields.len();
        row.fields.extend(parent.fields);
        row.inherited.push((offset, parent.class_name));
        row.inherited.extend(
            parent
                .inherited
                .into_iter()
                .map(|(start, name)| (offset + start, name)),
        );
        row
    }

    pub(super) fn declarations(&self) -> impl Iterator<Item = (&str, &[MetricField])> {
        let own = std::iter::once((0, self.getClassName()));
        let parents = self
            .inherited
            .iter()
            .map(|(start, name)| (*start, name.as_str()));
        own.chain(parents)
            .enumerate()
            .map(move |(i, (start, name))| {
                let end = self.inherited.get(i).map_or(self.fields.len(), |p| p.0);
                (name, &self.fields[start..end])
            })
    }

    pub fn withFormatter(mut self, formatter: FormatUtil) -> Self {
        self.formatter = formatter;
        self
    }
    pub fn getClassName(&self) -> &str {
        &self.class_name
    }
    pub fn fields(&self) -> &[MetricField] {
        &self.fields
    }
    pub fn fieldsMut(&mut self) -> &mut [MetricField] {
        &mut self.fields
    }

    /// Java's explicit null check applies only on the left. An empty string
    /// on the left can equal null on the right, so this method deliberately
    /// does not implement the symmetric Rust PartialEq contract.
    pub fn equals(&self, other: &Self) -> bool {
        self.class_name == other.class_name
            && self.fields.len() == other.fields.len()
            && self.fields.iter().zip(&other.fields).all(|(left, right)| {
                if left.name != right.name {
                    return false;
                }
                if matches!(left.value, FormatValue::Null) {
                    return matches!(right.value, FormatValue::Null);
                }
                self.formatter.format(&left.value) == self.formatter.format(&right.value)
            })
    }
    pub fn hashCode(&self) -> i32 {
        self.fields.iter().fold(0i32, |hash, field| {
            hash.wrapping_mul(31)
                .wrapping_add(self.formatter.format(&field.value).javaHashCode())
        })
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for MetricBase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for field in &self.fields {
            writeln!(f, "{}\t{}", field.name, self.formatter.format(&field.value))?;
        }
        Ok(())
    }
}
