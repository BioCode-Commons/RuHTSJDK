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

//! CRAM block compression methods. Their numeric IDs match their ordinals.
#![allow(non_camel_case_types, non_snake_case)]
use super::super::super::CRAMException;
use super::super::data_series_type::structure_enum;

structure_enum!(
    BlockCompressionMethod,
    "htsjdk.samtools.cram.structure.block",
    RAW,
    GZIP,
    BZIP2,
    LZMA,
    RANS,
    RANSNx16,
    ADAPTIVE_ARITHMETIC,
    FQZCOMP,
    NAME_TOKENISER,
);

impl BlockCompressionMethod {
    pub const fn getMethodId(self) -> i32 {
        self.ordinal()
    }
    pub fn byId(id: i32) -> Result<Self, CRAMException> {
        Self::values().get(id as usize).copied().ok_or_else(|| {
            CRAMException::withMessage(format!("Could not find BlockCompressionMethod for: {id}"))
        })
    }
}
