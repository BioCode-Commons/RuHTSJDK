//! Shared decoder state. Only the contexts seen on the preceding call
//! are reset, including rows touched before a decoding failure.
#![allow(non_snake_case)]
use super::{Constants, RANSDecodingSymbol as Symbol};
use std::io;

pub trait RANSDecode {
    fn uncompress(&mut self, input: &[u8]) -> io::Result<Vec<u8>>;
}
const SIZE: usize = Constants::NUMBER_OF_SYMBOLS as usize;
const TOTAL: usize = Constants::TOTAL_FREQ as usize;

pub(super) struct DecodingTables {
    pub(super) frequencies: Vec<[i32; SIZE]>,
    pub(super) lookup: Vec<[u8; TOTAL]>,
    pub(super) symbols: Vec<[Symbol; SIZE]>,
    used: [bool; SIZE],
    used_rows: Vec<usize>,
}
impl Default for DecodingTables {
    fn default() -> Self {
        Self {
            frequencies: vec![[0; SIZE]; SIZE],
            lookup: vec![[0; TOTAL]; SIZE],
            symbols: vec![[Symbol::default(); SIZE]; SIZE],
            used: [false; SIZE],
            used_rows: Vec::with_capacity(SIZE),
        }
    }
}
impl DecodingTables {
    pub(super) fn markRowUsed(&mut self, row: usize) {
        if !self.used[row] {
            self.used[row] = true;
            self.used_rows.push(row);
        }
    }
    pub(super) fn resetDecoderState(&mut self) {
        for row in self.used_rows.drain(..) {
            self.used[row] = false;
            self.frequencies[row].fill(0);
            self.symbols[row].fill(Symbol::default());
            // As in HTSJDK, new frequency ranges overwrite the lookup bytes.
        }
    }
}
