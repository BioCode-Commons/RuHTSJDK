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

//! A CRAM substitution can carry either a code or the explicit pair of
//! symbols. Assigning a code preserves both stored symbols.
#![allow(non_snake_case, non_upper_case_globals)]
use super::ReadFeature;
use std::fmt;

#[derive(Clone, Copy, Debug)]
pub struct Substitution {
    position: i32,
    base: i8,
    reference: i8,
    code: i8,
}
impl Substitution {
    pub const NO_CODE: i32 = -1;
    pub const operator: i8 = b'X' as i8;
    pub const fn new(position: i32, code: i8) -> Self {
        Self {
            position,
            base: -1,
            reference: -1,
            code,
        }
    }
    pub const fn fromBases(position: i32, base: i8, reference: i8) -> Self {
        Self {
            position,
            base,
            reference,
            code: Self::NO_CODE as i8,
        }
    }
    pub const fn getPosition(&self) -> i32 {
        self.position
    }
    pub const fn getOperator(&self) -> i8 {
        Self::operator
    }
    pub const fn getCode(&self) -> i8 {
        self.code
    }
    pub fn setCode(&mut self, code: i8) {
        self.code = code;
    }
    pub const fn getBase(&self) -> i8 {
        self.base
    }
    pub const fn getReferenceBase(&self) -> i8 {
        self.reference
    }
    /// Java distinguishes an absent code from a present code. It compares
    /// the bases only when both codes are nonnegative. Out-of-range negative
    /// codes can make this relation nontransitive, so it is exposed explicitly.
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        let Some(other) = other.into() else {
            return false;
        };
        if self.position != other.position || (self.code == -1) != (other.code == -1) {
            return false;
        }
        self.code < 0
            || other.code < 0
            || (self.base == other.base && self.reference == other.reference)
    }
    pub fn hashCode(&self) -> i32 {
        let result = 31i32.wrapping_add(self.position);
        if self.code == -1 {
            return result;
        }
        result
            .wrapping_mul(31)
            .wrapping_add(i32::from(self.base))
            .wrapping_mul(31)
            .wrapping_add(i32::from(self.reference))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl ReadFeature for Substitution {
    fn getOperator(&self) -> i8 {
        Self::operator
    }
    fn getPosition(&self) -> i32 {
        self.position
    }
}
impl fmt::Display for Substitution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Java sign-extends a byte when casting it to a UTF-16 code unit.
        let symbol = |b: i8| char::from_u32(u32::from(b as u16)).unwrap();
        write!(
            f,
            "X@{}\\{}{}",
            self.position,
            symbol(self.base),
            symbol(self.reference)
        )
    }
}
