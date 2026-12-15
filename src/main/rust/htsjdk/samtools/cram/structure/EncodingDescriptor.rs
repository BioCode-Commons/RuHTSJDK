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

//! Encoding identifier and the opaque parameter bytes from the encoding map.
#![allow(non_snake_case)]
use super::{cram_header::byte_array_hash, EncodingID};
use crate::htsjdk::samtools::util::StringUtil;
use std::{
    fmt,
    hash::{Hash, Hasher},
};

#[derive(Clone, Debug)]
pub struct EncodingDescriptor<T = Vec<u8>> {
    id: EncodingID,
    parameters: T,
}

impl<T: AsRef<[u8]>> EncodingDescriptor<T> {
    /// Accept owned or borrowed parameter storage without copying its contents.
    pub fn new(id: EncodingID, parameters: T) -> Self {
        Self { id, parameters }
    }
    pub const fn getEncodingID(&self) -> EncodingID {
        self.id
    }
    pub fn getEncodingParameters(&self) -> &[u8] {
        self.parameters.as_ref()
    }
    pub fn getEncodingParametersMut(&mut self) -> &mut [u8]
    where
        T: AsMut<[u8]>,
    {
        self.parameters.as_mut()
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool
    where
        T: 'a,
    {
        other.into().is_some_and(|value| self == value)
    }
    /// The byte-array part uses Java's signed bytes. The enum contributes its
    /// native identity token, independent of the JVM process.
    pub fn hashCode(&self) -> i32 {
        self.id
            .hashCode()
            .wrapping_mul(31)
            .wrapping_add(byte_array_hash(self.getEncodingParameters()))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<T: AsRef<[u8]>, U: AsRef<[u8]>> PartialEq<EncodingDescriptor<U>> for EncodingDescriptor<T> {
    fn eq(&self, other: &EncodingDescriptor<U>) -> bool {
        self.id == other.id && self.getEncodingParameters() == other.getEncodingParameters()
    }
}
impl<T: AsRef<[u8]>> Eq for EncodingDescriptor<T> {}
impl<T: AsRef<[u8]>> Hash for EncodingDescriptor<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
        self.getEncodingParameters().hash(state);
    }
}
impl<T: AsRef<[u8]>> fmt::Display for EncodingDescriptor<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The Java copyOfRange pads short arrays to 20 bytes. Longer arrays
        // are rendered in full.
        let bytes = self.getEncodingParameters();
        write!(f, "{}: ({}", self.id, StringUtil::bytesToHexString(bytes))?;
        for _ in bytes.len()..20 {
            f.write_str("00")?;
        }
        f.write_str(")")
    }
}
