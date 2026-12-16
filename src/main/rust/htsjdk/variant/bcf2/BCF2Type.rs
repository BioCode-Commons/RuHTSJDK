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

//! BCF integer widths, raw float bits and missing sentinels.
//! The wire type ID differs from the enum ordinal for FLOAT and CHAR.
#![allow(non_snake_case)]
use super::{BCF2Error as Error, BCF2Utils};
use crate::htsjdk::variant::variantcontext::VariantAttribute;
use std::{
    fmt,
    io::{Read, Write},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BCF2Type {
    MISSING,
    INT8,
    INT16,
    INT32,
    FLOAT,
    CHAR,
}
impl BCF2Type {
    pub const fn values() -> [Self; 6] {
        [
            Self::MISSING,
            Self::INT8,
            Self::INT16,
            Self::INT32,
            Self::FLOAT,
            Self::CHAR,
        ]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::MISSING => "MISSING",
            Self::INT8 => "INT8",
            Self::INT16 => "INT16",
            Self::INT32 => "INT32",
            Self::FLOAT => "FLOAT",
            Self::CHAR => "CHAR",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|v| v.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.variant.bcf2.BCF2Type.{name}"))
    }
    pub const fn getSizeInBytes(self) -> i32 {
        match self {
            Self::MISSING => 0,
            Self::INT8 | Self::CHAR => 1,
            Self::INT16 => 2,
            Self::INT32 | Self::FLOAT => 4,
        }
    }
    pub const fn getID(self) -> i32 {
        match self {
            Self::FLOAT => 5,
            Self::CHAR => 7,
            _ => self.ordinal(),
        }
    }
    pub const fn withinRange(self, v: i64) -> bool {
        let bound = match self {
            Self::INT8 => 127,
            Self::INT16 => 32767,
            Self::INT32 => 2147483647,
            _ => 0,
        };
        v >= -bound && v <= bound
    }
    pub const fn getMissingJavaValue(self) -> VariantAttribute {
        VariantAttribute::Null
    }
    pub const fn getMissingBytes(self) -> i32 {
        match self {
            Self::MISSING | Self::CHAR => 0,
            Self::INT8 => i8::MIN as i32,
            Self::INT16 => i16::MIN as i32,
            Self::INT32 => i32::MIN,
            Self::FLOAT => 0x7f800001,
        }
    }
    pub const fn isMissingType(self) -> bool {
        matches!(self, Self::MISSING)
    }
    pub const fn isIntegerType(self) -> bool {
        matches!(self, Self::INT8 | Self::INT16 | Self::INT32)
    }
    pub fn read(self, input: &mut (impl Read + ?Sized)) -> Result<i32, Error> {
        if self.isMissingType() {
            return Err(Error::argument("Cannot read MISSING type"));
        }
        let mut bytes = [0; 4];
        for b in &mut bytes[..self.getSizeInBytes() as usize] {
            *b = BCF2Utils::readByte(input)? as u8;
        }
        Ok(match self {
            Self::INT8 | Self::CHAR => i32::from(bytes[0] as i8),
            Self::INT16 => i32::from(i16::from_le_bytes([bytes[0], bytes[1]])),
            _ => i32::from_le_bytes(bytes),
        })
    }
    pub fn write(self, value: i32, out: &mut (impl Write + ?Sized)) -> Result<(), Error> {
        if self.isMissingType() {
            return Err(Error::argument("Cannot write MISSING type"));
        }
        for b in &value.to_le_bytes()[..self.getSizeInBytes() as usize] {
            out.write_all(std::slice::from_ref(b))?;
        }
        Ok(())
    }
}
impl fmt::Display for BCF2Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
