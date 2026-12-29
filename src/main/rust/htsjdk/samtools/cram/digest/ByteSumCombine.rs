//! Bytewise addition modulo 256 for CRAM digest tags.
#![allow(non_snake_case)]
use super::Combine;
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind};

#[derive(Clone, Copy, Debug, Default)]
pub struct ByteSumCombine;
impl ByteSumCombine {
    pub const fn new() -> Self {
        Self
    }

    /// Update the original storage, including the successfully processed
    /// prefix when a short update causes an array bounds error.
    pub fn combineInto<'a>(&self, state: &'a mut [u8], update: &[u8]) -> io::Result<&'a mut [u8]> {
        for (i, value) in state.iter_mut().enumerate() {
            let addend = update.get(i).ok_or_else(|| {
                thrown::array_index(
                    ErrorKind::InvalidInput,
                    format!("Index {i} out of bounds for length {}", update.len()),
                )
            })?;
            *value = value.wrapping_add(*addend);
        }
        Ok(state)
    }
}
impl Combine<Vec<u8>> for ByteSumCombine {
    fn combine(&self, mut state: Vec<u8>, update: Vec<u8>) -> io::Result<Vec<u8>> {
        self.combineInto(&mut state, &update)?;
        Ok(state)
    }
    fn update(&self, state: &mut Vec<u8>, update: Vec<u8>) -> io::Result<()> {
        self.combineInto(state, &update)?;
        Ok(())
    }
}
