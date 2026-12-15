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

//! Compatibility surface for the legacy HTSJDK 5.0.0 tag utility.
#![allow(non_snake_case, deprecated)]

use super::SAMTag;

macro_rules! legacy_fields {
    ($($name:ident),+ $(,)?) => {
        /// Legacy tag constants. New code should use [`SAMTag`] directly.
        pub struct SAMTagUtil {
            $(pub $name: i16,)+
        }

        impl SAMTagUtil {
            /// Java's implicit public `SAMTagUtil()` constructor.
            pub const fn new() -> Self {
                Self { $($name: SAMTag::$name.getBinaryTag()),+ }
            }
        }
    };
}

// SAMTagUtil predates the OA tag. Retain exactly the fields of this class.
legacy_fields! {
    AM, AS, BC, BQ, BZ, CB, CC, CG, CM, CO, CP, CQ, CR, CS, CT, CY, E2, FI, FS, FT, FZ,
    GC, GS, GQ, LB, H0, H1, H2, HI, IH, MC, MF, MI, MD, MQ, NH, NM, OQ, OP, OC, OF,
    OR, OX, PG, PQ, PT, PU, QT, Q2, QX, R2, RG, RT, RX, S2, SA, SM, SQ, TC, U2, UQ,
}

impl SAMTagUtil {
    pub fn getSingleton() -> &'static Self {
        static INSTANCE: SAMTagUtil = SAMTagUtil::new();
        &INSTANCE
    }

    pub fn makeBinaryTag(&self, tag: &str) -> Result<i16, String> {
        SAMTag::makeBinaryTag(tag)
    }

    pub fn makeStringTag(&self, tag: i16) -> Result<&'static str, String> {
        SAMTag::makeStringTag(tag)
    }
}

impl Default for SAMTagUtil {
    fn default() -> Self {
        Self::new()
    }
}
