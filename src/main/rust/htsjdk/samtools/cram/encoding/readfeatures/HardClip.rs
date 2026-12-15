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

//! Hard-clip length at a read position.
#![allow(non_snake_case, non_upper_case_globals)]
use super::ReadFeature;
use std::fmt;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct HardClip {
    position: i32,
    length: i32,
}
impl HardClip {
    pub const operator: i8 = b'H' as i8;
    pub const fn new(position: i32, length: i32) -> Self {
        Self { position, length }
    }
    pub const fn getOperator(&self) -> i8 {
        Self::operator
    }
    pub const fn getPosition(&self) -> i32 {
        self.position
    }
    pub const fn getLength(&self) -> i32 {
        self.length
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        31i32
            .wrapping_add(self.position)
            .wrapping_mul(31)
            .wrapping_add(self.length)
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl ReadFeature for HardClip {
    fn getPosition(&self) -> i32 {
        self.position
    }
    fn getOperator(&self) -> i8 {
        Self::operator
    }
}
impl fmt::Display for HardClip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "HardClip[position={}; length={}] ",
            self.position, self.length
        )
    }
}
