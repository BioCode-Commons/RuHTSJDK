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

//! CRAM's 26-byte file definition, including the mutable content identifier.
#![allow(non_snake_case)]
use super::super::common::CRAMVersion;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct CramHeader {
    version: CRAMVersion,
    id: [u8; 20],
}

impl CramHeader {
    pub const MAGIC: [u8; 4] = *b"CRAM";
    pub const CRAM_MAGIC_LENGTH: i32 = Self::MAGIC.len() as i32;
    pub const CRAM_ID_LENGTH: i32 = 20;
    pub const CRAM_VERSION_LENGTH: i32 = 2;
    pub const CRAM_HEADER_LENGTH: i32 =
        Self::CRAM_MAGIC_LENGTH + Self::CRAM_VERSION_LENGTH + Self::CRAM_ID_LENGTH;

    /// Java copies only min(String.length(), 20) bytes of the UTF-8 encoding.
    /// String.length() counts UTF-16 code units, so a partial code point may
    /// appear in the resulting raw byte array.
    pub fn new<'a>(version: CRAMVersion, id: impl Into<Option<&'a str>>) -> Self {
        let mut bytes = [0; Self::CRAM_ID_LENGTH as usize];
        if let Some(text) = id.into() {
            let count = text.encode_utf16().take(bytes.len()).count();
            bytes[..count].copy_from_slice(&text.as_bytes()[..count]);
        }
        Self { version, id: bytes }
    }
    pub const fn getId(&self) -> &[u8; 20] {
        &self.id
    }
    pub(crate) fn getIdMut(&mut self) -> &mut [u8; 20] {
        &mut self.id
    }
    pub const fn getCRAMVersion(&self) -> CRAMVersion {
        self.version
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        self.version
            .hashCode()
            .wrapping_mul(31)
            .wrapping_add(byte_array_hash(&self.id))
    }
}

pub(super) fn byte_array_hash(data: &[u8]) -> i32 {
    data.iter().fold(1i32, |value, &byte| {
        value.wrapping_mul(31).wrapping_add(i32::from(byte as i8))
    })
}
