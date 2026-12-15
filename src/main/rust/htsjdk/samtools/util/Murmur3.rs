/*
 * Copyright (C) 2011 The Guava Authors
 *
 * Licensed under the Apache License, Version 2.0 (the "License"); you may not use this file except
 * in compliance with the License. You may obtain a copy of the License at
 *
 * http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software distributed under the License
 * is distributed on an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express
 * or implied. See the License for the specific language governing permissions and limitations under
 * the License.
 *
 * MurmurHash3 was written by Austin Appleby, and is placed in the public
 * domain. The author hereby disclaims copyright to this source code.
 *
 * Source:
 * http://code.google.com/p/smhasher/source/browse/trunk/MurmurHash3.cpp
 * (Modified to adapt to Guava coding conventions and to use the HashFunction interface)
 *
 * Modified to remove stuff Clojure doesn't need, placed under clojure.lang namespace,
 * all fns made static, added hashOrdered/Unordered
 *
 * Modified again by Tim Fennell to remove code not needed by HTSJDK, to make methods non-static (so that different uses can
 * supply different seed values without colliding) and to comform to HTSJDK coding conventions where possible.
 *
 * @author Austin Appleby
 * @author Dimitris Andreou
 * @author Kurt Alfred Kluever
 */

//! Rust adaptation of HTSJDK 5.0.0's Murmur3_32 over UTF-16 code units.
#![allow(non_snake_case)]
#[derive(Clone, Copy, Debug)]
pub struct Murmur3 {
    seed: u32,
}
impl Murmur3 {
    pub const fn new(seed: i32) -> Self {
        Self { seed: seed as u32 }
    }
    pub fn hashUnencodedChars(&self, input: &str) -> i32 {
        let mut state = self.seed;
        // ASCII code units can be paired directly without UTF-8 decoding.
        if input.is_ascii() {
            let (pairs, tail) = input.as_bytes().as_chunks::<2>();
            for pair in pairs {
                let word = u32::from(pair[0]) | (u32::from(pair[1]) << 16);
                state = Self::mixH1(state, Self::mixK1(word));
            }
            if let [last] = tail {
                state ^= Self::mixK1(u32::from(*last));
            }
            return Self::fmix(state, (input.len() as u32).wrapping_mul(2)) as i32;
        }
        let mut bytes = 0u32;
        let mut units = input.encode_utf16();
        while let Some(low) = units.next() {
            bytes = bytes.wrapping_add(2);
            let Some(high) = units.next() else {
                state ^= Self::mixK1(u32::from(low));
                break;
            };
            bytes = bytes.wrapping_add(2);
            let word = u32::from(low) | (u32::from(high) << 16);
            state = Self::mixH1(state, Self::mixK1(word));
        }
        Self::fmix(state, bytes) as i32
    }
    fn mixK1(word: u32) -> u32 {
        word.wrapping_mul(0xcc9e2d51)
            .rotate_left(15)
            .wrapping_mul(0x1b873593)
    }
    fn mixH1(state: u32, word: u32) -> u32 {
        (state ^ word)
            .rotate_left(13)
            .wrapping_mul(5)
            .wrapping_add(0xe6546b64)
    }
    fn fmix(mut state: u32, len: u32) -> u32 {
        state ^= len;
        state = (state ^ (state >> 16)).wrapping_mul(0x85ebca6b);
        state = (state ^ (state >> 13)).wrapping_mul(0xc2b2ae35);
        state ^ (state >> 16)
    }
}
