//! SAM/BAM reader validation policy from HTSJDK 5.0.0.
#![allow(non_snake_case)]

use std::fmt;

/// Validation policy beyond the checks required to decode a record.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Default)]
pub enum ValidationStringency {
    /// Reject invalid records.
    #[default]
    STRICT,
    /// Report warnings and continue wherever possible.
    LENIENT,
    /// Continue like LENIENT without emitting warnings.
    SILENT,
}

impl ValidationStringency {
    pub const DEFAULT_STRINGENCY: Self = Self::STRICT;

    pub const fn values() -> &'static [Self] {
        &[Self::STRICT, Self::LENIENT, Self::SILENT]
    }

    pub const fn ordinal(self) -> i32 {
        self as i32
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::STRICT => "STRICT",
            Self::LENIENT => "LENIENT",
            Self::SILENT => "SILENT",
        }
    }

    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .iter()
            .copied()
            .find(|v| v.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.samtools.ValidationStringency.{name}"))
    }
}

impl fmt::Display for ValidationStringency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
