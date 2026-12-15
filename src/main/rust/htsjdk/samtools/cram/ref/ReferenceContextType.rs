//! Reference context categories, in Java declaration order.
#![allow(non_snake_case, non_camel_case_types)]

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum ReferenceContextType {
    MULTIPLE_REFERENCE_TYPE,
    UNMAPPED_UNPLACED_TYPE,
    SINGLE_REFERENCE_TYPE,
}
impl ReferenceContextType {
    pub const fn values() -> &'static [Self] {
        &[
            Self::MULTIPLE_REFERENCE_TYPE,
            Self::UNMAPPED_UNPLACED_TYPE,
            Self::SINGLE_REFERENCE_TYPE,
        ]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::MULTIPLE_REFERENCE_TYPE => "MULTIPLE_REFERENCE_TYPE",
            Self::UNMAPPED_UNPLACED_TYPE => "UNMAPPED_UNPLACED_TYPE",
            Self::SINGLE_REFERENCE_TYPE => "SINGLE_REFERENCE_TYPE",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .iter()
            .copied()
            .find(|item| item.name() == name)
            .ok_or_else(|| {
                format!("No enum constant htsjdk.samtools.cram.ref.ReferenceContextType.{name}")
            })
    }
    pub fn valueOfNullable(name: Option<&str>) -> Result<Self, String> {
        Self::valueOf(name.ok_or("Name is null")?)
    }
    pub const fn compareTo(self, other: &Self) -> i32 {
        self.ordinal() - other.ordinal()
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    /// Stable local identity in place of the JVM's process-local enum hash.
    pub const fn hashCode(self) -> i32 {
        self.ordinal() + 1
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl std::fmt::Display for ReferenceContextType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
