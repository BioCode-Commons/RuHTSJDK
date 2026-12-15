/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Standard and locally reserved tag keys from HTSJDK 5.0.0.
use super::SAMTag;
#[derive(Default)]
pub struct ReservedTagConstants;
impl ReservedTagConstants {
    pub const fn new() -> Self {
        Self
    }
    pub const READ_GROUP_ID: &'static str = SAMTag::RG.name();
    pub const PROGRAM_GROUP_ID: &'static str = SAMTag::PG.name();
    pub const XN: &'static str = "XN";
    pub const NM: &'static str = SAMTag::NM.name();
    pub const XQ: &'static str = "XQ";
    pub const XT: &'static str = "XT";
    pub const XS: &'static str = "XS";
    pub const XF: &'static str = "XF";
    pub const OQ: &'static str = SAMTag::OQ.name();
    pub const OC: &'static str = "OC";
}
