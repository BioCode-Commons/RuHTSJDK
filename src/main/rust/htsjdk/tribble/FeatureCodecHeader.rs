/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! A typed header and its exclusive byte end. An offset of zero skips no input.
#![allow(non_snake_case)]

#[derive(Debug, Clone)]
pub struct FeatureCodecHeader<T> {
    header_value: Option<T>,
    header_end: i64,
}

impl<T> FeatureCodecHeader<T> {
    pub const NO_HEADER_END: i64 = 0;
    pub const EMPTY_HEADER: Self = Self {
        header_value: None,
        header_end: Self::NO_HEADER_END,
    };

    pub fn new(header_value: Option<T>, header_end: i64) -> Result<Self, &'static str> {
        if header_end < 0 {
            return Err("Header end < 0");
        }
        Ok(Self {
            header_value,
            header_end,
        })
    }
    pub fn getHeaderValue(&self) -> Option<&T> {
        self.header_value.as_ref()
    }
    pub fn getHeaderEnd(&self) -> i64 {
        self.header_end
    }
    pub fn skipHeaderBytes(&self) -> bool {
        self.header_end != Self::NO_HEADER_END
    }
}
