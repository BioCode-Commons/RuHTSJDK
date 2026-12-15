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

//! A single inserted symbol.
#![allow(non_snake_case, non_upper_case_globals)]
use super::base_quality_score::code_point;
use super::ReadFeature;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct InsertBase {
    position: i32,
    base: i8,
}
impl InsertBase {
    pub const operator: i8 = b'i' as i8;
    pub const fn new(position: i32, base: i8) -> Self {
        Self { position, base }
    }
    pub const fn getOperator(&self) -> i8 {
        Self::operator
    }
    pub const fn getPosition(&self) -> i32 {
        self.position
    }
    pub const fn getBase(&self) -> i8 {
        self.base
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        31i32
            .wrapping_add(self.position)
            .wrapping_mul(31)
            .wrapping_add(i32::from(self.base))
    }
    pub fn toString(&self) -> Result<String, String> {
        Ok(format!("i@{}\\{}", self.position, code_point(self.base)?))
    }
}
impl ReadFeature for InsertBase {
    fn getPosition(&self) -> i32 {
        self.position
    }
    fn getOperator(&self) -> i8 {
        Self::operator
    }
}
