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

//! A single quality score stored as a signed byte.
#![allow(non_snake_case, non_upper_case_globals)]
use super::ReadFeature;

// StringBuilder.appendCodePoint widens the signed byte to a Java int.
pub(super) fn code_point(value: i8) -> Result<char, String> {
    if value < 0 {
        return Err(format!(
            "Not a valid Unicode code point: 0x{:X}",
            i32::from(value)
        ));
    }
    Ok(char::from(value as u8))
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct BaseQualityScore {
    position: i32,
    score: i8,
}
impl BaseQualityScore {
    pub const operator: i8 = b'Q' as i8;
    pub const fn new(position: i32, score: i8) -> Self {
        Self { position, score }
    }
    pub const fn getOperator(&self) -> i8 {
        Self::operator
    }
    pub const fn getPosition(&self) -> i32 {
        self.position
    }
    pub const fn getQualityScore(&self) -> i8 {
        self.score
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        31i32
            .wrapping_add(self.position)
            .wrapping_mul(31)
            .wrapping_add(i32::from(self.score))
    }
    pub fn toString(&self) -> Result<String, String> {
        Ok(format!("Q@{}#{}", self.position, code_point(self.score)?))
    }
}
impl ReadFeature for BaseQualityScore {
    fn getPosition(&self) -> i32 {
        self.position
    }
    fn getOperator(&self) -> i8 {
        Self::operator
    }
}
