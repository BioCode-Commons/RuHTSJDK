//! Frequency accumulation for CRAM byte and integer alphabets.
//!
//! The iteration order of the map decides on the code lengths of symbols with
//! equal frequencies, so it has to be that of `java.util.HashMap`.
#![allow(non_snake_case)]
use super::{HuffmanParams, HuffmanTree};
use crate::htsjdk::samtools::cram::common::MutableInt;
use java_behavior::hash_map::{JavaHashMap, JavaKey};

pub struct HuffmanParamsCalculator<T: JavaKey>(JavaHashMap<T, MutableInt>);

impl<T: JavaKey> Default for HuffmanParamsCalculator<T> {
    fn default() -> Self {
        Self(JavaHashMap::new())
    }
}
impl<T: Copy + Ord + JavaKey> HuffmanParamsCalculator<T> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn addSymbolObservations(&mut self, symbol: T, n: i32) -> Result<(), String> {
        if n <= 0 {
            return Err("number of observations must be > 0".to_owned());
        }
        self.0.compute(symbol, |_, frequency| {
            Some(match frequency {
                None => MutableInt::withValue(n),
                Some(mut frequency) => {
                    frequency.incrementValue(n);
                    frequency
                }
            })
        });
        Ok(())
    }

    pub fn getHuffmanParams(&self) -> Result<HuffmanParams<T>, String> {
        let entries = self
            .0
            .iter()
            .map(|(&symbol, frequency)| (symbol, frequency.clone()));
        HuffmanTree::buildTree(entries)?
            .ok_or("no symbols to encode")?
            .getHuffmanParams()
    }
}
