//! A CRC32 is computed independently for every record. The digest tag
//! contains the combined value in little-endian order.
#![allow(non_snake_case)]
use super::{AbstractSerialDigest, Combine, IntegerSumCombine};
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind};

pub struct Crc32Hasher<C = IntegerSumCombine> {
    combine: Option<C>,
    pub value: Option<i32>,
    last: i32,
}
impl<C: Combine<i32>> Crc32Hasher<C> {
    pub fn new(combine: C) -> Self {
        Self::withOptionalCombine(Some(combine))
    }

    /// Java does not use the combiner until a second value is added.
    pub fn withOptionalCombine(combine: Option<C>) -> Self {
        Self {
            combine,
            value: None,
            last: 0,
        }
    }
    pub fn add(&mut self, data: &[u8]) -> io::Result<()> {
        <Self as AbstractSerialDigest<i32>>::add(self, data)
    }
    pub fn resetAndUpdate(&mut self, data: &[u8]) {
        self.last = crc32fast::hash(data) as i32;
    }
    pub const fn getValue(&self) -> i32 {
        self.last
    }
    pub fn asByteArray(&self) -> io::Result<Vec<u8>> {
        self.value.map(|n| n.to_le_bytes().to_vec()).ok_or_else(|| {
            thrown::null_pointer(
                ErrorKind::InvalidInput,
                "Cannot invoke \"java.lang.Integer.intValue()\" because \"this.value\" is null",
            )
        })
    }
}
impl<C: Combine<i32>> AbstractSerialDigest<i32> for Crc32Hasher<C> {
    fn resetAndUpdate(&mut self, data: &[u8]) {
        Crc32Hasher::resetAndUpdate(self, data);
    }
    fn getValue(&mut self) -> i32 {
        Crc32Hasher::getValue(self)
    }
    fn asByteArray(&mut self) -> io::Result<Vec<u8>> {
        Crc32Hasher::asByteArray(self)
    }
    fn accumulator(&mut self) -> (&mut Option<i32>, Option<&dyn Combine<i32>>) {
        (
            &mut self.value,
            self.combine.as_ref().map(|c| c as &dyn Combine<i32>),
        )
    }
}
