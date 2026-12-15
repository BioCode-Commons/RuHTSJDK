/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! SAM auxiliary tag names and short codes from HTSJDK 5.0.0.
#![allow(non_snake_case)]

use std::fmt;
use std::sync::OnceLock;

macro_rules! tags {
    ($( $(#[$meta:meta])* $tag:ident ),+ $(,)?) => {
        /// Standard tags in upstream declaration order.
        #[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
        pub enum SAMTag {
            $( $(#[$meta])* $tag, )+
        }

        #[allow(deprecated)]
        impl SAMTag {
            pub const fn values() -> &'static [Self] {
                &[$(Self::$tag),+]
            }

            pub const fn name(self) -> &'static str {
                match self { $(Self::$tag => stringify!($tag)),+ }
            }

            pub fn valueOf(name: &str) -> Result<Self, String> {
                match name {
                    $(stringify!($tag) => Ok(Self::$tag),)+
                    _ => Err(format!("No enum constant htsjdk.samtools.SAMTag.{name}")),
                }
            }
        }
    };
}

tags! {
    AM, AS, BC, BQ, BZ, CB, CC, CG, CM, CO, CP, CQ, CR, CS, CT, CY, E2, FI, FS, FT, FZ,
    #[deprecated(note = "Retained for compatibility")] GC,
    #[deprecated(note = "Retained for compatibility")] GS,
    #[deprecated(note = "Retained for compatibility")] GQ,
    LB, H0, H1, H2, HI, IH, MC,
    #[deprecated(note = "Retained for compatibility")] MF,
    MI, MD, MQ, NH, NM, OA, OQ, OP, OC, OF, OR, OX, PG, PQ, PT, PU, Q2, QT, QX, R2, RG,
    #[deprecated(note = "Use BC")] RT,
    RX,
    #[deprecated(note = "Retained for compatibility")] S2,
    SA, SM,
    #[deprecated(note = "Retained for compatibility")] SQ,
    TC, U2, UQ,
}

impl SAMTag {
    pub const fn ordinal(self) -> i32 {
        self as i32
    }

    /// Pack the two Java UTF-16 code units, with the first in the low byte.
    /// This also accepts application-specific tags outside the enum.
    pub fn makeBinaryTag(tag: &str) -> Result<i16, String> {
        let mut chars = tag.encode_utf16();
        match (chars.next(), chars.next(), chars.next()) {
            (Some(lo), Some(hi), None) => Ok(((hi << 8) | lo) as i16),
            _ => Err(format!("String tag does not have length() == 2: {tag}")),
        }
    }

    /// Unpack two unsigned bytes as characters and share the cached string.
    /// HTSJDK's array has `Short.MAX_VALUE` slots, so 32767 is also invalid.
    pub fn makeStringTag(tag: i16) -> Result<&'static str, String> {
        static TAGS: [OnceLock<String>; i16::MAX as usize] =
            [const { OnceLock::new() }; i16::MAX as usize];
        let cell = TAGS
            .get(tag as usize)
            .ok_or_else(|| format!("Index {tag} out of bounds for length {}", TAGS.len()))?;
        Ok(cell
            .get_or_init(|| {
                let [lo, hi] = tag.to_le_bytes();
                String::from_iter([char::from(lo), char::from(hi)])
            })
            .as_str())
    }

    /// Return the precomputable little-endian representation of a standard tag.
    pub const fn getBinaryTag(self) -> i16 {
        let name = self.name().as_bytes();
        i16::from_le_bytes([name[0], name[1]])
    }
}

impl fmt::Display for SAMTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
