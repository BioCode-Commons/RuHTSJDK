/*
 * The MIT License
 *
 * Author: Pierre Lindenbaum PhD @yokofakun
 *  Institut du Thorax - Nantes - France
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

//! SAM record flags in HTSJDK 5.0.0 declaration order.
#![allow(non_camel_case_types, non_snake_case)]

use std::collections::HashSet;
use std::fmt;

// Each Java enum constant has a distinct ordinal. Two constants share bit 0x100.
macro_rules! flags {
    ($( $(#[$meta:meta])* $name:ident ($bit:literal, $description:literal) ),+ $(,)?) => {
        /// Individual flags, including the historical secondary-alignment alias.
        #[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
        pub enum SAMFlag {
            $( $(#[$meta])* $name, )+
        }

        #[allow(deprecated)]
        impl SAMFlag {
            pub const fn values() -> &'static [Self] {
                &[$(Self::$name),+]
            }

            pub const fn name(self) -> &'static str {
                match self { $(Self::$name => stringify!($name)),+ }
            }

            pub const fn intValue(self) -> i32 {
                match self { $(Self::$name => $bit),+ }
            }

            pub const fn getDescription(self) -> &'static str {
                match self { $(Self::$name => $description),+ }
            }
        }
    };
}

flags! {
    READ_PAIRED(0x1, "Template having multiple segments in sequencing"),
    PROPER_PAIR(0x2, "Each segment properly aligned according to the aligner"),
    READ_UNMAPPED(0x4, "Segment unmapped"),
    MATE_UNMAPPED(0x8, "Next segment in the template unmapped"),
    READ_REVERSE_STRAND(0x10, "SEQ being reverse complemented"),
    MATE_REVERSE_STRAND(0x20, "SEQ of the next segment in the template being reverse complemented"),
    FIRST_OF_PAIR(0x40, "The first segment in the template"),
    SECOND_OF_PAIR(0x80, "The last segment in the template"),
    SECONDARY_ALIGNMENT(0x100, "Secondary alignment"),
    #[deprecated(note = "Use SECONDARY_ALIGNMENT")]
    NOT_PRIMARY_ALIGNMENT(0x100, "Secondary alignment"),
    READ_FAILS_VENDOR_QUALITY_CHECK(0x200, "Not passing quality controls"),
    DUPLICATE_READ(0x400, "PCR or optical duplicate"),
    SUPPLEMENTARY_ALIGNMENT(0x800, "Supplementary alignment"),
}

impl SAMFlag {
    pub const fn ordinal(self) -> i32 {
        self as i32
    }

    /// English label with lowercase words separated by spaces.
    pub fn getLabel(self) -> String {
        self.name().to_ascii_lowercase().replace('_', " ")
    }

    /// Java `valueOf(int)` returns the first exact match in declaration order.
    pub fn valueOf(flag: i32) -> Option<Self> {
        Self::values()
            .iter()
            .copied()
            .find(|f| f.intValue() == flag)
    }

    /// Java's compiler-generated `valueOf(String)`.
    pub fn valueOfName(name: &str) -> Result<Self, String> {
        Self::findByName(name)
            .ok_or_else(|| format!("No enum constant htsjdk.samtools.SAMFlag.{name}"))
    }

    /// Look up an exact, case-sensitive name. A null name maps to `None`.
    pub fn findByName<'a>(name: impl Into<Option<&'a str>>) -> Option<Self> {
        let name = name.into()?;
        Self::values().iter().copied().find(|f| f.name() == name)
    }

    pub const fn isSet(self, flag: i32) -> bool {
        self.intValue() & flag != 0
    }

    pub const fn isUnset(self, flag: i32) -> bool {
        !self.isSet(flag)
    }

    /// Include both secondary-alignment constants if bit 0x100 is set.
    pub fn getFlags(flag: i32) -> HashSet<Self> {
        Self::values()
            .iter()
            .copied()
            .filter(|f| f.isSet(flag))
            .collect()
    }
}

impl fmt::Display for SAMFlag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
