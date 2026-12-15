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

//! Terminal node holding the source symbol and its frequency.
#![allow(non_snake_case)]
use super::HuffmanBitCode;
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct HuffmanLeaf<T> {
    pub symbol: T,
    pub frequency: i32,
}
impl<T: Copy + Ord> HuffmanLeaf<T> {
    pub fn new(symbol: T, frequency: i32) -> Self {
        Self { symbol, frequency }
    }
    pub fn getCodeWords(
        &self,
        code: i32,
        length: i32,
        out: &mut BTreeMap<T, HuffmanBitCode<T>>,
    ) -> Result<(), String> {
        out.insert(self.symbol, HuffmanBitCode::new(self.symbol, code, length)?);
        Ok(())
    }
}
