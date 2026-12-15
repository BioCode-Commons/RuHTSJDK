//! Range coder parameters. Preserve the raw signed integer for Display.
//! Only the low byte is emitted as format flags.
#![allow(non_snake_case)]
/// Java RangeParams.ORDER.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum RangeOrder {
    ZERO,
    ONE,
}
impl RangeOrder {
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
                format!("No enum constant htsjdk.samtools.cram.compression.range.RangeParams.ORDER.{name}")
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
impl std::fmt::Display for RangeOrder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
impl RangeOrder {
    pub fn fromInt(order: i32) -> Result<Self, String> {
        Self::values()
            .get(order as usize)
            .copied()
            .ok_or_else(|| format!("Unknown Range order: {order}"))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RangeParams {
    flags: i32,
}
impl RangeParams {
    pub const ORDER_FLAG_MASK: i32 = 0x01;
    pub const EXT_FLAG_MASK: i32 = 0x04;
    pub const STRIPE_FLAG_MASK: i32 = 0x08;
    pub const NOSZ_FLAG_MASK: i32 = 0x10;
    pub const CAT_FLAG_MASK: i32 = 0x20;
    pub const RLE_FLAG_MASK: i32 = 0x40;
    pub const PACK_FLAG_MASK: i32 = 0x80;

    pub const fn new(flags: i32) -> Self {
        Self { flags }
    }
    pub const fn getFormatFlags(&self) -> i32 {
        self.flags & 0xff
    }
    pub const fn getOrder(&self) -> RangeOrder {
        if self.flags & Self::ORDER_FLAG_MASK == 0 {
            RangeOrder::ZERO
        } else {
            RangeOrder::ONE
        }
    }
    pub const fn isExternalCompression(&self) -> bool {
        self.flags & Self::EXT_FLAG_MASK != 0
    }
    pub const fn isStripe(&self) -> bool {
        self.flags & Self::STRIPE_FLAG_MASK != 0
    }
    pub const fn isNosz(&self) -> bool {
        self.flags & Self::NOSZ_FLAG_MASK != 0
    }
    pub const fn isCAT(&self) -> bool {
        self.flags & Self::CAT_FLAG_MASK != 0
    }
    pub const fn isRLE(&self) -> bool {
        self.flags & Self::RLE_FLAG_MASK != 0
    }
    pub const fn isPack(&self) -> bool {
        self.flags & Self::PACK_FLAG_MASK != 0
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl std::fmt::Display for RangeParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RangeParams{{formatFlags={}}}", self.flags)
    }
}
