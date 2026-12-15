/*
 * The MIT License
 * <p/>
 * Copyright (c) 2014 The Broad Institute
 * <p/>
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 * <p/>
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 * <p/>
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Compare header attributes in priority order, using Java UTF-16 ordering.
//! A missing value precedes a present one, as in the upstream implementation.

use super::{util::JavaComparable, AbstractSAMHeaderRecord};

#[derive(Clone, Debug)]
pub struct SAMHeaderRecordComparator {
    attributes: Vec<String>,
}

impl SAMHeaderRecordComparator {
    pub fn new<S: Into<String>>(attributes: impl IntoIterator<Item = S>) -> Self {
        Self {
            attributes: attributes.into_iter().map(Into::into).collect(),
        }
    }
    pub fn compare<T: AbstractSAMHeaderRecord + ?Sized>(&self, left: &T, right: &T) -> i32 {
        for key in &self.attributes {
            let result = match (left.getAttribute(key), right.getAttribute(key)) {
                (None, None) => continue,
                (None, Some(_)) => -1,
                (Some(_), None) => 1,
                (Some(a), Some(b)) => a.javaCompareTo(b),
            };
            if result != 0 {
                return result;
            }
        }
        0
    }
}
