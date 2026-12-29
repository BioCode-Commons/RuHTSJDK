//! FQZComp global flags, selector mapping and ordered parameter blocks.
#![allow(non_snake_case)]
use super::{FQZGlobalFlags, FQZParam, FQZUtils};
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind};

#[derive(Clone, Debug)]
pub struct FQZParams {
    flags: FQZGlobalFlags,
    blocks: Vec<FQZParam>,
    max_selector: i32,
    max_symbol: i32,
    selector: [i32; 256],
}
impl FQZParams {
    pub fn new(input: &mut &[u8]) -> io::Result<Self> {
        let flags = FQZGlobalFlags::new(input)?;
        // Java reads this count as a signed byte, but the selector as unsigned.
        let n = if flags.isMultiParam() {
            FQZUtils::byte(input)? as i8 as i32
        } else {
            1
        };
        let mut max_selector = if n > 1 { n } else { 0 };
        let mut selector = [0; 256];
        if flags.hasSelectorTable() {
            max_selector = FQZUtils::byte(input)?;
            FQZUtils::readArray(input, &mut selector, 256)?;
        } else {
            if n < 0 {
                return Err(FQZUtils::bounds(n, 256));
            }
            for (i, slot) in selector.iter_mut().enumerate() {
                *slot = (i as i32).min(n - 1);
            }
        }
        if n < 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("Illegal Capacity: {n}"),
            ));
        }
        let mut max_symbol = 0;
        let mut blocks = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let block = FQZParam::new(input, 256)?;
            max_symbol = max_symbol.max(block.getMaxSymbols());
            blocks.push(block);
        }
        Ok(Self {
            flags,
            blocks,
            max_selector,
            max_symbol,
            selector,
        })
    }
    pub const fn getFQZFlags(&self) -> FQZGlobalFlags {
        self.flags
    }
    pub fn getFQZParamList(&self) -> &[FQZParam] {
        &self.blocks
    }
    pub fn getFQZParamListMut(&mut self) -> &mut Vec<FQZParam> {
        &mut self.blocks
    }
    pub const fn getMaxSelector(&self) -> i32 {
        self.max_selector
    }
    pub const fn getMaxSymbol(&self) -> i32 {
        self.max_symbol
    }
    pub fn getSelectorTable(&self) -> &[i32] {
        &self.selector
    }
    pub fn getSelectorTableMut(&mut self) -> &mut [i32] {
        &mut self.selector
    }
}
