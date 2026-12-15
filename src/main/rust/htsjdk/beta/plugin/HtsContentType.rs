//! Plugin content categories in HTSJDK declaration order.
#![allow(non_camel_case_types, non_snake_case)]

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HtsContentType {
    HAPLOID_REFERENCE,
    ALIGNED_READS,
    VARIANT_CONTEXTS,
    FEATURES,
}

impl HtsContentType {
    pub const fn values() -> &'static [Self] {
        &[
            Self::HAPLOID_REFERENCE,
            Self::ALIGNED_READS,
            Self::VARIANT_CONTEXTS,
            Self::FEATURES,
        ]
    }

    pub const fn ordinal(self) -> i32 {
        self as i32
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::HAPLOID_REFERENCE => "HAPLOID_REFERENCE",
            Self::ALIGNED_READS => "ALIGNED_READS",
            Self::VARIANT_CONTEXTS => "VARIANT_CONTEXTS",
            Self::FEATURES => "FEATURES",
        }
    }

    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .iter()
            .copied()
            .find(|value| value.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.beta.plugin.HtsContentType.{name}"))
    }

    pub fn valueOfNullable(name: Option<&str>) -> Result<Self, String> {
        Self::valueOf(name.ok_or("Name is null")?)
    }

    pub const fn compareTo(&self, other: &Self) -> i32 {
        self.ordinal() - other.ordinal()
    }

    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into().is_some_and(|value| value == self)
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for HtsContentType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
