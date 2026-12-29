//! One FQZComp parameter block, including optional context tables.
#![allow(non_snake_case)]
use super::FQZUtils;
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind};

#[derive(Clone, Debug)]
pub struct FQZParam {
    context: i32,
    flags: i32,
    fixed_len: i32,
    max_symbols: i32,
    history: i32,
    location: i32,
    positions: i32,
    map: Vec<i32>,
    quality: Vec<i32>,
    position: Option<Vec<i32>>,
    delta: Option<Vec<i32>>,
}
impl FQZParam {
    pub fn new(input: &mut &[u8], number_of_symbols: i32) -> io::Result<Self> {
        let context = FQZUtils::byte(input)? | (FQZUtils::byte(input)? << 8);
        let flags = FQZUtils::byte(input)?;
        let max_symbols = FQZUtils::byte(input)?;
        let history = FQZUtils::byte(input)?;
        let location = FQZUtils::byte(input)?;
        let positions = FQZUtils::byte(input)?;
        if number_of_symbols < 0 {
            return Err(thrown::negative_size(
                ErrorKind::InvalidInput,
                number_of_symbols.to_string(),
            ));
        }
        let n = number_of_symbols as usize;
        // A valid block must fit the fixed 1024-entry quality context table.
        // Limit temporary allocation before the matching Java bounds error.
        let mut map = vec![0; n.min(1024)];
        if flags & 0x10 != 0 {
            for i in 0..max_symbols {
                let value = FQZUtils::byte(input)?;
                *map.get_mut(i as usize)
                    .ok_or_else(|| FQZUtils::bounds(i, n))? = value;
            }
        } else {
            for (i, item) in map.iter_mut().enumerate() {
                *item = i as i32;
            }
        }
        let mut quality = vec![0; 1024];
        if history >> 4 > 0 && flags & 0x80 != 0 {
            FQZUtils::readArray(input, &mut quality, number_of_symbols)?;
        } else {
            if n > quality.len() {
                return Err(FQZUtils::bounds(1024, 1024));
            }
            for (i, item) in quality[..n].iter_mut().enumerate() {
                *item = i as i32;
            }
        }
        let position = if flags & 0x20 != 0 {
            let mut table = vec![0; 1024];
            FQZUtils::readArray(input, &mut table, 1024)?;
            Some(table)
        } else {
            None
        };
        let delta = if flags & 0x40 != 0 {
            let mut table = vec![0; n];
            FQZUtils::readArray(input, &mut table, number_of_symbols)?;
            Some(table)
        } else {
            None
        };
        Ok(Self {
            context,
            flags,
            fixed_len: flags & 0x04,
            max_symbols,
            history,
            location,
            positions,
            map,
            quality,
            position,
            delta,
        })
    }
    pub const fn getContext(&self) -> i32 {
        self.context
    }
    pub const fn isDoDedup(&self) -> bool {
        self.flags & 0x02 != 0
    }
    /// Initially the fixed-length flag's raw mask (0 or 4).
    pub const fn getFixedLen(&self) -> i32 {
        self.fixed_len
    }
    pub fn setFixedLen(&mut self, value: i32) {
        self.fixed_len = value;
    }
    pub const fn isDoSel(&self) -> bool {
        self.flags & 0x08 != 0
    }
    pub const fn isDoQmap(&self) -> bool {
        self.flags & 0x10 != 0
    }
    pub const fn isDoPos(&self) -> bool {
        self.flags & 0x20 != 0
    }
    pub const fn isDoDelta(&self) -> bool {
        self.flags & 0x40 != 0
    }
    pub const fn isDoQtab(&self) -> bool {
        self.flags & 0x80 != 0
    }
    pub const fn getMaxSymbols(&self) -> i32 {
        self.max_symbols
    }
    pub const fn getQualityContextBits(&self) -> i32 {
        self.history >> 4
    }
    pub const fn getQualityContextShift(&self) -> i32 {
        self.history & 15
    }
    pub const fn getQualityContextLocation(&self) -> i32 {
        self.location >> 4
    }
    pub const fn getSelectorContextLocation(&self) -> i32 {
        self.location & 15
    }
    pub const fn getPositionContextLocation(&self) -> i32 {
        self.positions >> 4
    }
    pub const fn getDeltaContextLocation(&self) -> i32 {
        self.positions & 15
    }
    pub fn getQualityMap(&self) -> &[i32] {
        &self.map
    }
    pub fn getQualityMapMut(&mut self) -> &mut [i32] {
        &mut self.map
    }
    pub fn getQualityContextTable(&self) -> &[i32] {
        &self.quality
    }
    pub fn getQualityContextTableMut(&mut self) -> &mut [i32] {
        &mut self.quality
    }
    pub fn getPositionContextTable(&self) -> Option<&[i32]> {
        self.position.as_deref()
    }
    pub fn getPositionContextTableMut(&mut self) -> Option<&mut [i32]> {
        self.position.as_deref_mut()
    }
    pub fn getDeltaContextTable(&self) -> Option<&[i32]> {
        self.delta.as_deref()
    }
    pub fn getDeltaContextTableMut(&mut self) -> Option<&mut [i32]> {
        self.delta.as_deref_mut()
    }
}
