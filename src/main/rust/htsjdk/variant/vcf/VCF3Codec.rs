/*
 * Copyright (c) 2012 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Legacy VCF 3.2 and 3.3 reader, including the "0" passing filter.
#![allow(non_snake_case)]
pub struct VCF3Codec(super::AbstractVCFCodec);
impl VCF3Codec {
    pub const VCF3_MAGIC_HEADER: &'static str = "##fileformat=VCFv3";

    /// Owned snapshot for existing Rust callers.
    pub fn parseFilters(&self, field: &str) -> Result<Option<Vec<String>>, super::VCFCodecError> {
        self.0.parseFilters(field)
    }
    /// Java-compatible list view, sharing the same cache as FILTER and FORMAT/FT.
    pub fn parseFiltersView(
        &self,
        field: &str,
    ) -> Result<Option<super::VCFFilterList>, super::VCFCodecError> {
        self.0.parseFiltersView(field)
    }
}
super::abstract_vcf_codec::codec_traits!(VCF3Codec, true, VCF3_MAGIC_HEADER);
