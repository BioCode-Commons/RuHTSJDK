//! Common format flags and order of a CRAM rANS codec.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::SAMException;

pub trait RANSParams {
    fn getFormatFlags(&self) -> i32;
    fn getOrder(&self) -> RANSOrder;
}

/// Java RANSParams.ORDER.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum RANSOrder {
    ZERO,
    ONE,
}
impl RANSOrder {
    pub const fn values() -> &'static [Self] {
        &[Self::ZERO, Self::ONE]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::ZERO => "ZERO",
            Self::ONE => "ONE",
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
                format!("No enum constant htsjdk.samtools.cram.compression.rans.RANSParams.ORDER.{name}")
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
impl std::fmt::Display for RANSOrder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
impl RANSOrder {
    pub fn fromInt(order: i32) -> Result<Self, SAMException> {
        let values = Self::values();
        values.get(order as usize).copied().ok_or_else(|| {
            let message = format!("Index {order} out of bounds for length {}", values.len());
            let class = "java.lang.ArrayIndexOutOfBoundsException";
            let cause = SAMException::withClassName(class, message);
            SAMException::withMessageAndCause(format!("Unknown rANS order: {order}"), cause)
                .ofClass("java.lang.IllegalArgumentException")
        })
    }
}
