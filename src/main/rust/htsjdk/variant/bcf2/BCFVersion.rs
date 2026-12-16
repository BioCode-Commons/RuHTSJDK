/*
 * Copyright (c) 2012 The Broad Institute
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

//! BCF file signature and version octets.
#![allow(non_snake_case)]
use std::{
    fmt,
    io::{self, Read, Write},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BCFVersion {
    majorVersion: i32,
    minorVersion: i32,
}
impl BCFVersion {
    pub const MAGIC_HEADER_START: &'static [u8; 3] = b"BCF";
    pub const fn new(majorVersion: i32, minorVersion: i32) -> Self {
        Self {
            majorVersion,
            minorVersion,
        }
    }
    pub const fn getMajorVersion(self) -> i32 {
        self.majorVersion
    }
    pub const fn getMinorVersion(self) -> i32 {
        self.minorVersion
    }
    /// The three-byte signature is one bulk read. A successful signature
    /// followed by EOF reports -1 in any absent version octet.
    pub fn readBCFVersion(input: &mut (impl Read + ?Sized)) -> io::Result<Option<Self>> {
        let mut magic = [0; 3];
        if input.read(&mut magic)? != magic.len() || &magic != Self::MAGIC_HEADER_START {
            return Ok(None);
        }
        let mut byte = || -> io::Result<i32> {
            let mut b = [0];
            Ok(if input.read(&mut b)? == 0 {
                -1
            } else {
                i32::from(b[0])
            })
        };
        Ok(Some(Self::new(byte()?, byte()?)))
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub const fn hashCode(self) -> i32 {
        self.majorVersion
            .wrapping_mul(31)
            .wrapping_add(self.minorVersion)
    }
    pub fn write(self, out: &mut (impl Write + ?Sized)) -> io::Result<()> {
        out.write_all(Self::MAGIC_HEADER_START)?;
        out.write_all(&[self.majorVersion as u8])?;
        out.write_all(&[self.minorVersion as u8])
    }
}
impl fmt::Display for BCFVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BCF{}.{}", self.majorVersion, self.minorVersion)
    }
}
