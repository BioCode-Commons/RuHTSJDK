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
//! Mutable signed integer with the wrapping arithmetic of a Java int.
#![allow(non_snake_case)]

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct MutableInt {
    pub value: i32,
}

impl MutableInt {
    pub const fn new() -> Self {
        Self::withValue(0)
    }

    pub const fn withValue(initial: i32) -> Self {
        Self { value: initial }
    }

    pub fn incrementValue(&mut self, increment: i32) -> &mut Self {
        self.value = self.value.wrapping_add(increment);
        self
    }

    pub const fn hashCode(&self) -> i32 {
        self.value
    }

    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into().is_some_and(|value| value == self)
    }
}
