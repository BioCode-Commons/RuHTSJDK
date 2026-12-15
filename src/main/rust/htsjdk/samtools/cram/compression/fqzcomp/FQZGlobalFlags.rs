//! Global FQZComp format byte.
#![allow(non_snake_case)]
use super::FQZUtils;
use std::io;
#[derive(Clone, Copy, Debug)]
pub struct FQZGlobalFlags(i32);
impl FQZGlobalFlags {
    pub const MULTI_PARAM_FLAG_MASK: i32 = 0x01;
    pub const SELECTOR_TABLE_FLAG_MASK: i32 = 0x02;
    pub const DO_REVERSE_FLAG_MASK: i32 = 0x04;
    pub fn new(input: &mut &[u8]) -> io::Result<Self> {
        Ok(Self(FQZUtils::byte(input)?))
    }
    pub const fn isMultiParam(self) -> bool {
        self.0 & Self::MULTI_PARAM_FLAG_MASK != 0
    }
    pub const fn hasSelectorTable(self) -> bool {
        self.0 & Self::SELECTOR_TABLE_FLAG_MASK != 0
    }
    pub const fn doReverse(self) -> bool {
        self.0 & Self::DO_REVERSE_FLAG_MASK != 0
    }
}
