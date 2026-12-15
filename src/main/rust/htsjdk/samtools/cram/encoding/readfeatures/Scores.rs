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

//! A contiguous array of signed score bytes.
#![allow(non_snake_case, non_upper_case_globals)]
use super::bases::{array_string, hash_bytes};
use super::ReadFeature;
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Scores {
    position: i32,
    scores: Option<Vec<u8>>,
}
impl Scores {
    pub const operator: i8 = b'q' as i8;
    pub fn new(position: i32, scores: impl Into<Option<Vec<u8>>>) -> Self {
        Self {
            position,
            scores: scores.into(),
        }
    }
    pub const fn getOperator(&self) -> i8 {
        Self::operator
    }
    pub const fn getPosition(&self) -> i32 {
        self.position
    }
    pub fn getScores(&self) -> Option<&[u8]> {
        self.scores.as_deref()
    }
    pub fn getScoresMut(&mut self) -> Option<&mut [u8]> {
        self.scores.as_deref_mut()
    }
    pub fn setScores(&mut self, scores: impl Into<Option<Vec<u8>>>) {
        self.scores = scores.into();
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        31i32
            .wrapping_add(self.position)
            .wrapping_mul(31)
            .wrapping_add(hash_bytes(self.getScores()))
    }
    pub fn toString(&self) -> Result<String, String> {
        let text = array_string(self.getScores())?;
        Ok(format!(
            "Scores[position={}; scores={text}] ",
            self.position
        ))
    }
}
impl ReadFeature for Scores {
    fn getPosition(&self) -> i32 {
        self.position
    }
    fn getOperator(&self) -> i8 {
        Self::operator
    }
}
