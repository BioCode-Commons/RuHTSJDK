/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! A symbol, its integer codeword and the number of transmitted bits.
#![allow(non_snake_case)]
use std::fmt;

#[derive(Clone, Copy, Debug)]
pub struct HuffmanBitCode<T> {
    symbol: T,
    code: i32,
    length: i32,
}
impl<T> HuffmanBitCode<T> {
    pub fn new(symbol: T, code: i32, length: i32) -> Result<Self, String> {
        if length > 31 {
            return Err(format!(
                "Huffman codeword of length {length} exceeds the maximum length of 31"
            ));
        }
        Ok(Self {
            symbol,
            code,
            length,
        })
    }
    pub fn getSymbol(&self) -> T
    where
        T: Copy,
    {
        self.symbol
    }
    pub const fn getCodeWord(&self) -> i32 {
        self.code
    }
    pub const fn getCodeWordBitLength(&self) -> i32 {
        self.length
    }
    pub fn getBitCodeWithPrefix(&self) -> String {
        format!(
            "{:0width$b}",
            self.code,
            width = self.length.max(0) as usize
        )
    }
    pub fn toString(&self) -> String
    where
        T: fmt::Display,
    {
        self.to_string()
    }
}
impl<T: fmt::Display> fmt::Display for HuffmanBitCode<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Symbol: {} CodeWord: {} ({}) BitLength: {}",
            self.symbol,
            self.code,
            self.getBitCodeWithPrefix(),
            self.length
        )
    }
}
