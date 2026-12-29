/*
 * Copyright (c) 2019 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Canonical Huffman codes in order of bit length and numerical symbol.
//! The class name follows the spelling in HTSJDK.
#![allow(non_snake_case)]
use super::{HuffmanBitCode, HuffmanParams};
use crate::htsjdk::samtools::cram::io::{BitInputStream, BitOutputStream};
use crate::htsjdk::samtools::cram::thrown;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Display,
    io::{self, ErrorKind},
};

#[derive(Debug)]
pub struct HuffmanCanoncialCodeGenerator<T> {
    codes: Vec<HuffmanBitCode<T>>,
    by_symbol: BTreeMap<T, usize>,
    lengths: Vec<i32>,
    by_code: BTreeMap<i32, usize>,
    limit: i32,
}

impl<T: Copy + Ord + Display> HuffmanCanoncialCodeGenerator<T> {
    pub fn newNullable(params: Option<&HuffmanParams<T>>) -> io::Result<Self> {
        Self::new(params.ok_or_else(|| {
            thrown::argument(
                ErrorKind::InvalidInput,
                "requires huffman params cannot be null.",
            )
        })?)
    }
    pub fn new(params: &HuffmanParams<T>) -> io::Result<Self> {
        let symbols = params.getSymbols();
        let mut ordered = BTreeSet::new();
        for (i, &len) in params.getCodeWordLengths().iter().enumerate() {
            let symbol = *symbols.get(i).ok_or_else(|| {
                let text = format!("Index {i} out of bounds for length {}", symbols.len());
                thrown::list_index(ErrorKind::InvalidInput, text)
            })?;
            ordered.insert((len, symbol));
        }
        let mut codes = Vec::with_capacity(ordered.len());
        let mut word = -1i32;
        let mut previous = 0;
        let mut maximum = 0;
        for (length, symbol) in ordered {
            word = word
                .wrapping_add(1)
                .wrapping_shl(length.wrapping_sub(previous) as u32);
            previous = length;
            // The reference checks the population count, even for oversubscribed alphabets.
            let ones = word.count_ones() as i32;
            if ones > length {
                let text = format!("Bit length ({ones}) for symbol ({symbol}) out of range");
                return Err(thrown::argument(ErrorKind::InvalidInput, text));
            }
            let code = HuffmanBitCode::new(symbol, word, length);
            codes.push(code.map_err(|text| thrown::argument(ErrorKind::InvalidInput, text))?);
            maximum = maximum.max(word);
        }
        let limit = maximum.wrapping_add(1);
        if limit < 0 {
            return Err(thrown::negative_size(
                ErrorKind::InvalidInput,
                limit.to_string(),
            ));
        }
        let mut by_symbol = BTreeMap::new();
        let mut by_code = BTreeMap::new();
        let mut lengths = Vec::new();
        // Sparse lookup avoids allocating 2^length entries for short alphabets
        // with long codes. Keep the same bounds failures as the dense array.
        for (i, code) in codes.iter().enumerate() {
            let word = code.getCodeWord();
            let length = code.getCodeWordBitLength();
            if word < 0 {
                let text = format!("Index {word} out of bounds for length {limit}");
                return Err(thrown::array_index(ErrorKind::InvalidInput, text));
            }
            if lengths.last() != Some(&length) {
                lengths.push(length);
            }
            by_symbol.insert(code.getSymbol(), i);
            by_code.insert(word, i);
        }
        Ok(Self {
            codes,
            by_symbol,
            lengths,
            by_code,
            limit,
        })
    }
    pub fn getCanonicalCodeWords(&self) -> &[HuffmanBitCode<T>] {
        &self.codes
    }
    pub fn getCodeWordLenForValue(&self, value: T) -> Result<i32, String> {
        self.by_symbol.get(&value).map(|&i|self.codes[i].getCodeWordBitLength()).ok_or_else(||"Cannot invoke \"htsjdk.samtools.cram.encoding.core.huffmanUtils.HuffmanBitCode.getCodeWordBitLength()\" because the return value of \"java.util.Map.get(Object)\" is null".to_owned())
    }
    pub fn write(&self, out: &mut (impl BitOutputStream + ?Sized), symbol: T) -> io::Result<i64> {
        let &index=self.by_symbol.get(&symbol).ok_or_else(||thrown::runtime(ErrorKind::InvalidInput, format!("Attempt to write a symbol ({symbol}) that is not in the symbol alphabet for this huffman encoder (found code word null).")))?;
        let code = &self.codes[index];
        let length = code.getCodeWordBitLength();
        out.writeBits(code.getCodeWord(), length)?;
        Ok(i64::from(length))
    }
    pub fn read(&self, input: &mut (impl BitInputStream + ?Sized)) -> io::Result<T> {
        let mut previous = 0;
        let mut word = 0i32;
        for &length in &self.lengths {
            let delta = length - previous;
            word = (word << delta) | input.readBits(delta)?;
            previous = length;
            if word < 0 || word >= self.limit {
                return Err(thrown::array_index(
                    ErrorKind::InvalidData,
                    format!("Index {word} out of bounds for length {}", self.limit),
                ));
            }
            if let Some(&index) = self.by_code.get(&word) {
                let code = &self.codes[index];
                if code.getCodeWordBitLength() == length {
                    return Ok(code.getSymbol());
                }
            }
        }
        if self.codes.is_empty() {
            return Err(thrown::runtime(
                ErrorKind::InvalidData,
                "Unable to map huffman code from input stream to a valid symbol",
            ));
        }
        // After the last group Java attempts to inspect the next code's length.
        let n = self.codes.len();
        Err(thrown::list_index(
            ErrorKind::InvalidData,
            format!("Index {n} out of bounds for length {n}"),
        ))
    }
}
