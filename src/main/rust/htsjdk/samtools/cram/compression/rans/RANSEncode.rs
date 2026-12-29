//! Common rANS encoder interface and reusable context-to-symbol tables.
#![allow(non_snake_case)]
use super::{Constants, RANSEncodingSymbol as Symbol, RANSParams};
use std::io;

pub trait RANSEncode<P: RANSParams> {
    fn compress(&mut self, input: &[u8], params: P) -> io::Result<Vec<u8>>;
}

const SIZE: usize = Constants::NUMBER_OF_SYMBOLS as usize;
pub(super) type Counts = [i32; SIZE];

pub(super) struct EncodingTables {
    symbols: Vec<[Symbol; SIZE]>,
}
impl Default for EncodingTables {
    fn default() -> Self {
        Self {
            symbols: vec![[Symbol::default(); SIZE]; SIZE],
        }
    }
}
impl EncodingTables {
    pub(super) fn getEncodingSymbols(&self) -> &[[Symbol; SIZE]] {
        &self.symbols
    }
    pub(super) fn buildSymsOrder0(&mut self, freq: &Counts) {
        Self::update(freq, &mut self.symbols[0]);
    }
    // Equivalence: EQH-CRAM-CONTEXTS
    pub(super) fn buildSymsOrder1(&mut self, freq: &[Counts]) {
        // Nx16 has an extra row counting occurrences of each context.
        // Absent contexts have no symbols to install.
        let counts = freq.get(SIZE);
        for (i, (row, symbols)) in freq.iter().zip(&mut self.symbols).enumerate() {
            if counts.is_none_or(|used| used[i] != 0) {
                Self::update(row, symbols);
            }
        }
    }
    fn update(freq: &Counts, symbols: &mut [Symbol; SIZE]) {
        let mut start = 0i32;
        // A symbol absent from the new table will not be encoded.
        for (&n, symbol) in freq.iter().zip(symbols) {
            if n != 0 {
                symbol.set(start, n, Constants::TOTAL_FREQ_SHIFT);
                start = start.wrapping_add(n);
            }
        }
    }
}
