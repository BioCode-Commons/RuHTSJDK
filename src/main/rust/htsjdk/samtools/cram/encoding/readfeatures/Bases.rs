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

//! A contiguous array of bases consumed from a CRAM feature stream.
#![allow(non_snake_case, non_upper_case_globals)]
use super::ReadFeature;
use crate::htsjdk::samtools::util::decode_utf8;

// Arrays.hashCode uses Java's signed byte values and hashes null as zero.
pub(super) fn hash_bytes(data: Option<&[u8]>) -> i32 {
    data.map_or(0, |bytes| {
        bytes.iter().fold(1i32, |h, &b| {
            h.wrapping_mul(31).wrapping_add(i32::from(b as i8))
        })
    })
}

// The reference uses the JVM's default charset, UTF-8 in the target runtime.
pub(super) fn array_string(data: Option<&[u8]>) -> Result<String, String> {
    let bytes = data.ok_or("Cannot read the array length because \"bytes\" is null")?;
    Ok(decode_utf8(bytes.to_vec()))
}
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Bases {
    position: i32,
    bases: Option<Vec<u8>>,
}
impl Bases {
    pub const operator: i8 = b'b' as i8;
    pub fn new(position: i32, bases: impl Into<Option<Vec<u8>>>) -> Self {
        Self {
            position,
            bases: bases.into(),
        }
    }
    pub const fn getOperator(&self) -> i8 {
        Self::operator
    }
    pub const fn getPosition(&self) -> i32 {
        self.position
    }
    pub fn getBases(&self) -> Option<&[u8]> {
        self.bases.as_deref()
    }
    pub fn getBasesMut(&mut self) -> Option<&mut [u8]> {
        self.bases.as_deref_mut()
    }
    pub fn setBases(&mut self, bases: impl Into<Option<Vec<u8>>>) {
        self.bases = bases.into();
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        31i32
            .wrapping_add(self.position)
            .wrapping_mul(31)
            .wrapping_add(hash_bytes(self.getBases()))
    }
    pub fn toString(&self) -> Result<String, String> {
        let text = array_string(self.getBases())?;
        Ok(format!("Bases[position={}; bases={text}] ", self.position))
    }
}
impl ReadFeature for Bases {
    fn getPosition(&self) -> i32 {
        self.position
    }
    fn getOperator(&self) -> i8 {
        Self::operator
    }
}
