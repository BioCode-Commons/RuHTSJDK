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

// Equivalence: EQH-CRAM-AHEAD
pub(crate) struct DecodingTables {
    // See EQH-CRAM-AHEAD
    // Prefix of each lookup row written since the start of a speculative slice.
    pub(super) written: Option<Box<[usize; SIZE]>>,

    pub(super) frequencies: Vec<[i32; SIZE]>,
    pub(super) lookup: Vec<[u8; TOTAL]>,
    pub(super) symbols: Vec<[Symbol; SIZE]>,
    used: [bool; SIZE],
    used_rows: Vec<usize>,
}
impl Default for DecodingTables {
    fn default() -> Self {
        Self {
            written: None,
            frequencies: vec![[0; SIZE]; SIZE],
            lookup: vec![[0; TOTAL]; SIZE],
            symbols: vec![[Symbol::default(); SIZE]; SIZE],
            used: [false; SIZE],
            used_rows: Vec::with_capacity(SIZE),
        }
    }
}
impl DecodingTables {
    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn start_slice(&mut self) {
        if let Some(written) = &mut self.written {
            written.fill(0);
        } else {
            self.written = Some(Box::new([0; SIZE]));
        }
    }

    pub(crate) fn speculative(&self) -> bool {
        self.written.is_some()
    }

    pub(crate) fn changes(&self) -> Vec<(usize, Vec<u8>)> {
        let mut changes = Vec::new();
        if let Some(written) = &self.written {
            for (row, &len) in written.iter().enumerate() {
                if len > 0 {
                    changes.push((row, self.lookup[row][..len].to_vec()));
                }
            }
        }
        changes
    }

    pub(crate) fn apply(&mut self, changes: Option<&[(usize, Vec<u8>)]>) {
        let Some(changes) = changes else {
            // An embedded reference starts with an independent decoder. Its
            // first table read resets frequencies and symbols as usual.
            self.lookup.fill([0; TOTAL]);
            return;
        };
        for (row, prefix) in changes {
            self.lookup[*row][..prefix.len()].copy_from_slice(prefix);
        }
    }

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
