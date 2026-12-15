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

//! CRAM encoding identifiers. Their numeric IDs match their ordinals.
#![allow(non_camel_case_types, non_snake_case)]
use super::data_series_type::structure_enum;

structure_enum!(
    EncodingID,
    "htsjdk.samtools.cram.structure",
    NULL,
    EXTERNAL,
    GOLOMB,
    HUFFMAN,
    BYTE_ARRAY_LEN,
    BYTE_ARRAY_STOP,
    BETA,
    SUBEXPONENTIAL,
    GOLOMB_RICE,
    GAMMA,
);

impl EncodingID {
    pub const fn getId(self) -> i32 {
        self.ordinal()
    }
    pub const fn isExternalEncoding(self) -> bool {
        matches!(
            self,
            Self::EXTERNAL | Self::BYTE_ARRAY_LEN | Self::BYTE_ARRAY_STOP
        )
    }
}
