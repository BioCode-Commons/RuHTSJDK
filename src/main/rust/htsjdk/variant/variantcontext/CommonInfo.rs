/*
 * Copyright (c) 2012 The Broad Institute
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

//! Shared variant metadata, quality, filter state and boxed attributes.
#![allow(non_snake_case, non_upper_case_globals)]
use super::{GenotypeError, VariantAttribute as Value, VariantAttributes};
use std::{
    collections::HashSet,
    fmt,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, LazyLock,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommonInfoError {
    IllegalArgument(String),
    IllegalState(String),
    Conversion(GenotypeError),
}
impl CommonInfoError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::IllegalState(_) => "java.lang.IllegalStateException",
            Self::Conversion(e) => e.className(),
        }
    }
    pub fn getMessage(&self) -> &str {
        match self {
            Self::IllegalArgument(s) | Self::IllegalState(s) => s,
            Self::Conversion(e) => e.getMessage(),
        }
    }
}
impl From<GenotypeError> for CommonInfoError {
    fn from(e: GenotypeError) -> Self {
        Self::Conversion(e)
    }
}
impl fmt::Display for CommonInfoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
impl std::error::Error for CommonInfoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Conversion(e) => Some(e),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct CommonInfo {
    name: Option<Arc<str>>,
    log10_p_error: f64,
    filters: Option<HashSet<String>>,
    attributes: VariantAttributes,
    identity: u32,
    /// The values are the pieces of a line of text. Its lists are ArrayLists.
    pub(super) from_text: bool,
}

// Object.toString() appears in several Java diagnostics. Give each Rust
// instance a stable process-local identifier that survives moves.
fn identity() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
impl Clone for CommonInfo {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            log10_p_error: self.log10_p_error,
            filters: self.filters.clone(),
            attributes: self.attributes.clone(),
            identity: identity(),
            from_text: self.from_text,
        }
    }
}
impl fmt::Display for CommonInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "htsjdk.variant.variantcontext.CommonInfo@{:x}",
            self.identity
        )
    }
}

impl CommonInfo {
    pub(crate) fn stored_attributes(&self) -> &VariantAttributes {
        &self.attributes
    }

    // Equivalence: EQH-VCF-AHEAD
    pub(super) fn assign_identity(&mut self) {
        self.identity = identity();
    }

    pub const serialVersionUID: i64 = 1;
    pub const NO_LOG10_PERROR: f64 = 1.0;
    pub fn new(
        name: Option<String>,
        log10PError: f64,
        filters: Option<HashSet<String>>,
        attributes: Option<VariantAttributes>,
    ) -> Result<Self, CommonInfoError> {
        Self::with_shared(name.map(Arc::from), log10PError, filters, attributes, false)
    }
    pub(super) fn with_shared(
        name: Option<Arc<str>>,
        log10PError: f64,
        filters: Option<HashSet<String>>,
        attributes: Option<VariantAttributes>,
        ahead: bool,
    ) -> Result<Self, CommonInfoError> {
        let mut info = Self {
            name,
            log10_p_error: Self::NO_LOG10_PERROR,
            filters,
            attributes: attributes.unwrap_or_default(),
            identity: if ahead { 0 } else { identity() },
            from_text: false,
        };
        info.setLog10PError(log10PError)?;
        Ok(info)
    }
    /// The metadata of a site for the next record: with the constructor's check of the quality
    /// and an identity of its own.
    pub(super) fn into_new_record(self) -> Result<Self, CommonInfoError> {
        let attributes = Some(self.attributes);
        let mut info = Self::with_shared(
            self.name,
            self.log10_p_error,
            self.filters,
            attributes,
            false,
        )?;
        info.from_text = self.from_text;
        Ok(info)
    }
    fn cast_error(&self, error: GenotypeError) -> CommonInfoError {
        CommonInfoError::Conversion(match error {
            GenotypeError::ClassCast(text) if self.from_text => {
                GenotypeError::ClassCast(text.replace(Value::SPLIT_STRINGS, Value::ARRAY_LIST))
            }
            error => error,
        })
    }
    /// The attributes of a site that nobody looks at again.
    pub(super) fn take_attributes(&mut self) -> VariantAttributes {
        std::mem::take(&mut self.attributes)
    }
    pub(super) fn shared_name(&self) -> Option<Arc<str>> {
        self.name.clone()
    }
    pub fn getName(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub fn setName<'a>(&mut self, name: impl Into<Option<&'a str>>) -> Result<(), CommonInfoError> {
        let name = name.into().ok_or_else(|| {
            CommonInfoError::IllegalArgument(format!("Name cannot be null {self}"))
        })?;
        self.name = Some(name.into());
        Ok(())
    }

    /// Distinguish filters that were never applied from a passing result.
    pub fn getFiltersMaybeNull(&self) -> Option<&HashSet<String>> {
        self.filters.as_ref()
    }
    // A shared builder view may remove names as well as add them. Keep
    // unapplied filters distinct from an applied, empty PASS set.
    pub(super) fn replace_filters(&mut self, filters: Option<HashSet<String>>) {
        self.filters = filters;
    }
    pub fn getFilters(&self) -> &HashSet<String> {
        static EMPTY: LazyLock<HashSet<String>> = LazyLock::new(HashSet::new);
        self.filters.as_ref().unwrap_or(&EMPTY)
    }
    pub fn filtersWereApplied(&self) -> bool {
        self.filters.is_some()
    }
    pub fn isFiltered(&self) -> bool {
        !self.getFilters().is_empty()
    }
    pub fn isNotFiltered(&self) -> bool {
        !self.isFiltered()
    }
    pub fn addFilter<'a>(
        &mut self,
        filter: impl Into<Option<&'a str>>,
    ) -> Result<(), CommonInfoError> {
        let filters = self.filters.get_or_insert_with(HashSet::new);
        let Some(filter) = filter.into() else {
            return Err(CommonInfoError::IllegalArgument(format!(
                "BUG: Attempting to add null filter {self}"
            )));
        };
        if !filters.insert(filter.to_owned()) {
            return Err(CommonInfoError::IllegalArgument(format!(
                "BUG: Attempting to add duplicate filter {filter} at {self}"
            )));
        }
        Ok(())
    }
    pub fn addFilters<S: AsRef<str>>(
        &mut self,
        filters: impl IntoIterator<Item = S>,
    ) -> Result<(), CommonInfoError> {
        for f in filters {
            self.addFilter(f.as_ref())?;
        }
        Ok(())
    }
    pub fn addFiltersOptional(
        &mut self,
        filters: Option<&[String]>,
    ) -> Result<(), CommonInfoError> {
        match filters {
            Some(filters) => self.addFilters(filters),
            None => Err(CommonInfoError::IllegalArgument(format!(
                "BUG: Attempting to add null filters at{self}"
            ))),
        }
    }

    pub fn hasLog10PError(&self) -> bool {
        self.log10_p_error != Self::NO_LOG10_PERROR
    }
    pub fn getLog10PError(&self) -> f64 {
        self.log10_p_error
    }
    pub fn getPhredScaledQual(&self) -> f64 {
        self.log10_p_error * -10.0 + 0.0
    }
    pub fn setLog10PError(&mut self, log10PError: f64) -> Result<(), CommonInfoError> {
        // HTSJDK tests the proposed value for positivity, then checks the
        // *previous* field for infinity and NaN. Preserve that ordering.
        if log10PError > 0.0 && log10PError != Self::NO_LOG10_PERROR {
            return Err(CommonInfoError::IllegalArgument(format!(
                "BUG: log10PError cannot be > 0 : {}",
                Value::Double(self.log10_p_error)
            )));
        }
        if self.log10_p_error.is_infinite() {
            return Err(CommonInfoError::IllegalArgument(
                "BUG: log10PError should not be Infinity".into(),
            ));
        }
        if self.log10_p_error.is_nan() {
            return Err(CommonInfoError::IllegalArgument(
                "BUG: log10PError should not be NaN".into(),
            ));
        }
        self.log10_p_error = log10PError;
        Ok(())
    }

    pub fn clearAttributes(&mut self) {
        self.attributes.clear();
    }
    pub fn getAttributes(&self) -> &VariantAttributes {
        &self.attributes
    }
    pub fn setAttributes(&mut self, map: Option<&VariantAttributes>) {
        self.attributes = map.cloned().unwrap_or_default();
    }
    pub fn putAttribute(
        &mut self,
        key: impl Into<String>,
        value: impl Into<Value>,
    ) -> Result<(), CommonInfoError> {
        self.putAttributeWithOverwrite(key, value, false)
    }
    pub fn putAttributeWithOverwrite(
        &mut self,
        key: impl Into<String>,
        value: impl Into<Value>,
        allowOverwrites: bool,
    ) -> Result<(), CommonInfoError> {
        let key = key.into();
        if !allowOverwrites && self.hasAttribute(&key) {
            return Err(CommonInfoError::IllegalState(format!(
                "Attempting to overwrite key->value binding: key = {key} this = {self}"
            )));
        }
        self.attributes.insert(key, value.into());
        Ok(())
    }
    pub fn removeAttribute(&mut self, key: &str) {
        self.attributes.remove(key);
    }
    pub fn putAttributes(
        &mut self,
        map: Option<&VariantAttributes>,
    ) -> Result<(), CommonInfoError> {
        let Some(map) = map else {
            return Ok(());
        };
        if self.attributes.is_empty() {
            self.attributes = map.clone();
        } else {
            for (key, value) in map {
                self.putAttribute(key, value.clone())?;
            }
        }
        Ok(())
    }
    pub fn hasAttribute(&self, key: &str) -> bool {
        self.attributes.contains_key(key)
    }
    pub fn getNumAttributes(&self) -> i32 {
        self.attributes.len() as i32
    }
    pub fn getAttribute(&self, key: &str) -> Option<&Value> {
        self.attributes.get(key)
    }
    pub fn getAttributeOrDefault<'a>(&'a self, key: &str, defaultValue: &'a Value) -> &'a Value {
        self.getAttribute(key).unwrap_or(defaultValue)
    }

    pub fn getAttributeAsList(&self, key: &str) -> Vec<Value> {
        match self.getAttribute(key) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::List(items)) => items.clone(),
            Some(Value::Integers(items)) => items.iter().copied().map(Value::Integer).collect(),
            Some(Value::Doubles(items)) => items.iter().copied().map(Value::Double).collect(),
            Some(Value::Alleles(items)) => items.iter().cloned().map(Value::Allele).collect(),
            Some(value) => vec![value.clone()],
        }
    }
    pub fn getAttributeAsStringList<'a>(
        &self,
        key: &str,
        defaultValue: impl Into<Option<&'a str>>,
    ) -> Vec<Option<String>> {
        let default_value = defaultValue.into();
        self.getAttributeAsList(key)
            .into_iter()
            .map(|v| {
                if matches!(v, Value::Null) {
                    default_value.map(str::to_owned)
                } else {
                    Some(v.to_string())
                }
            })
            .collect()
    }
    pub fn getAttributeAsIntList(
        &self,
        key: &str,
        defaultValue: impl Into<Option<i32>>,
    ) -> Result<Vec<Option<i32>>, CommonInfoError> {
        let default_value = defaultValue.into();
        self.getAttributeAsList(key)
            .into_iter()
            .map(|v| {
                Ok(match v {
                    Value::Null | Value::Missing => default_value,
                    Value::Long(n) => Some(n as i32),
                    Value::Float(x) => Some(x as i32),
                    Value::Double(x) => Some(x as i32),
                    _ => Some(v.as_int(0)?),
                })
            })
            .collect()
    }
    pub fn getAttributeAsDoubleList(
        &self,
        key: &str,
        defaultValue: impl Into<Option<f64>>,
    ) -> Result<Vec<Option<f64>>, CommonInfoError> {
        let default_value = defaultValue.into();
        self.getAttributeAsList(key)
            .into_iter()
            .map(|v| {
                Ok(match v {
                    Value::Null | Value::Missing => default_value,
                    Value::Integer(n) => Some(f64::from(n)),
                    Value::Long(n) => Some(n as f64),
                    Value::Float(x) => Some(f64::from(x)),
                    _ => Some(v.as_double(0.0)?),
                })
            })
            .collect()
    }
    pub fn getAttributeAsString<'a>(
        &self,
        key: &str,
        defaultValue: impl Into<Option<&'a str>>,
    ) -> Option<String> {
        match self.getAttribute(key) {
            None | Some(Value::Null) => defaultValue.into().map(str::to_owned),
            Some(v) => Some(v.to_string()),
        }
    }
    pub fn getAttributeAsInt(&self, key: &str, defaultValue: i32) -> Result<i32, CommonInfoError> {
        let value = self.getAttribute(key).unwrap_or(&Value::Null);
        value.as_int(defaultValue).map_err(|e| self.cast_error(e))
    }
    pub fn getAttributeAsDouble(
        &self,
        key: &str,
        defaultValue: f64,
    ) -> Result<f64, CommonInfoError> {
        match self.getAttribute(key) {
            Some(Value::Integer(n)) => Ok(f64::from(*n)),
            Some(v) => v.as_double(defaultValue).map_err(|e| self.cast_error(e)),
            None => Ok(defaultValue),
        }
    }
    pub fn getAttributeAsBoolean(
        &self,
        key: &str,
        defaultValue: bool,
    ) -> Result<bool, CommonInfoError> {
        match self.getAttribute(key) {
            None | Some(Value::Null) => Ok(defaultValue),
            Some(Value::Boolean(b)) => Ok(*b),
            Some(v) => {
                let text = v.string_cast().map_err(|e| self.cast_error(e))?;
                Ok(text.eq_ignore_ascii_case("true"))
            }
        }
    }
}
