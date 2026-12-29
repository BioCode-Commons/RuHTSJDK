/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */
//! A fast hash for maps and sets whose iteration order is never observed. It differs from process
//! to process. There is no counterpart in HTSJDK.
//!
//! The keys can be names from an input file, and a file must not be able to put many of them in one
//! place of a table. So the hash depends on random keys of the process. Names of more than eight
//! bytes go through the keyed hasher of the standard library. Shorter names and numbers are mixed
//! with a random start, which is enough against chosen input but no cryptographic hash.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, BuildHasherDefault, Hasher, RandomState};
use std::sync::LazyLock;

pub type FastHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;
pub type FastHashSet<K> = HashSet<K, BuildHasherDefault<FastHasher>>;

/// The hasher for long names, and the state in which each [`FastHasher`] begins.
static KEYS: LazyLock<(RandomState, u64)> = LazyLock::new(|| {
    let long = RandomState::new();
    let start = RandomState::new().hash_one(0);
    (long, start)
});

/// Multiplies one word at a time and folds the product.
#[derive(Clone, Copy)]
pub struct FastHasher(u64);

impl Default for FastHasher {
    #[inline]
    fn default() -> Self {
        Self(KEYS.1)
    }
}

impl FastHasher {
    #[inline]
    fn mix(&mut self, word: u64) {
        let product = u128::from(self.0 ^ word) * 0x9e37_79b9_7f4a_7c15;
        self.0 = product as u64 ^ (product >> 64) as u64;
    }
}

impl Hasher for FastHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        if bytes.len() > 8 {
            return self.mix(KEYS.0.hash_one(bytes));
        }
        let mut word = [0; 8];
        word[..bytes.len()].copy_from_slice(bytes);
        self.mix(u64::from_le_bytes(word));
    }

    #[inline]
    fn write_u8(&mut self, value: u8) {
        self.mix(value.into());
    }

    #[inline]
    fn write_u32(&mut self, value: u32) {
        self.mix(value.into());
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.mix(value);
    }

    #[inline]
    fn write_usize(&mut self, value: usize) {
        self.mix(value as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::Hash;

    /// The most keys that begin their search at one place of a table for all of them.
    fn fullest<K: Hash>(keys: impl Iterator<Item = K>) -> usize {
        let hasher = BuildHasherDefault::<FastHasher>::default();
        let mut places = vec![0; 1 << 16];
        for key in keys {
            places[(hasher.hash_one(key) & 0xffff) as usize] += 1;
        }
        places.into_iter().max().unwrap()
    }

    #[test]
    fn similar_keys_are_spread() {
        // A random hash gives about nine.
        let all = 0..1_u32 << 16;
        let number = |n: u32| char::from(b'0' + (n % 64) as u8);
        let text = |n: u32| [n, n >> 6, n >> 12].map(number).iter().collect::<String>();
        assert!(fullest(all.clone()) < 30);
        assert!(fullest(all.clone().map(|n| n << 16)) < 30);
        assert!(fullest(all.clone().map(|n| u64::from(n) << 48)) < 30);
        assert!(fullest(all.clone().map(text)) < 30);
        assert!(fullest(all.clone().map(|n| "chr1:".to_owned() + &text(n))) < 30);
        assert!(fullest(all.clone().map(|n| "a longer name:".to_owned() + &text(n))) < 30);
        assert!(fullest(all.map(|n| (n as u8, text(n >> 8), "x"))) < 30);
    }

    #[test]
    fn names_of_one_unkeyed_hash_are_told_apart() {
        // Two words a and b, for which rotate_left(a * k, 5) ^ b is the same.
        let multiplier = 0x517c_c1b7_2722_0a95_u64;
        let keys = (0..1_u64 << 16).map(|a| {
            let b = a.wrapping_mul(multiplier).rotate_left(5);
            [a.to_le_bytes(), b.to_le_bytes()].concat()
        });
        assert!(fullest(keys) < 30);
    }
}
