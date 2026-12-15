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

//! A branch contributes one bit to each descendant's code.
#![allow(non_snake_case)]
use super::{HuffmanBitCode, HuffmanTree};
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct HuffmanNode<T> {
    pub left: Box<HuffmanTree<T>>,
    pub right: Box<HuffmanTree<T>>,
    pub frequency: i32,
}
impl<T: Copy + Ord> HuffmanNode<T> {
    pub fn new(left: HuffmanTree<T>, right: HuffmanTree<T>) -> Self {
        let frequency = left.frequency().wrapping_add(right.frequency());
        Self {
            left: Box::new(left),
            right: Box::new(right),
            frequency,
        }
    }
    pub fn getCodeWords(
        &self,
        code: i32,
        length: i32,
        out: &mut BTreeMap<T, HuffmanBitCode<T>>,
    ) -> Result<(), String> {
        let bits = length.wrapping_add(1);
        self.left.getCodeWords(code << 1, bits, out)?;
        self.right.getCodeWords((code << 1) | 1, bits, out)
    }
}
