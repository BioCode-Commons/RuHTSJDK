//! rANS Nx16 parameters. Preserve the raw signed integer for Display.
//! Only the low byte is emitted as format flags.
#![allow(non_snake_case)]
use super::{RANSOrder, RANSParams};

#[derive(Debug, Clone, Copy)]
pub struct RANSNx16Params {
    flags: i32,
}
impl RANSNx16Params {
    pub const ORDER_FLAG_MASK: i32 = 0x01;
    pub const N32_FLAG_MASK: i32 = 0x04;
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
    pub const fn getOrder(&self) -> RANSOrder {
        if self.flags & Self::ORDER_FLAG_MASK == 0 {
            RANSOrder::ZERO
        } else {
            RANSOrder::ONE
        }
    }
    pub const fn getNumInterleavedRANSStates(&self) -> i32 {
        if self.flags & Self::N32_FLAG_MASK == 0 {
            4
        } else {
            32
        }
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
impl RANSParams for RANSNx16Params {
    fn getFormatFlags(&self) -> i32 {
        self.getFormatFlags()
    }
    fn getOrder(&self) -> RANSOrder {
        self.getOrder()
    }
}
impl std::fmt::Display for RANSNx16Params {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RANSNx16Params{{formatFlags={}}}", self.flags)
    }
}
