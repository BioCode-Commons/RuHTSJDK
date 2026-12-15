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

//! Common behavior of codecs that obtain locations by decoding one record.
#![allow(non_snake_case)]

use super::{CodecSource, Feature, FeatureCodec};
use std::{io, marker::PhantomData};

/// A Java class token maps to a name and a concrete Rust record type. The
/// name can identify a Java interface implemented by that record.
#[derive(Clone, Debug)]
pub struct AbstractFeatureCodec<T: Feature> {
    class_name: &'static str,
    record: PhantomData<fn() -> T>,
}

impl<T: Feature> AbstractFeatureCodec<T> {
    pub const fn new(class_name: &'static str) -> Self {
        Self {
            class_name,
            record: PhantomData,
        }
    }

    pub const fn getFeatureType(&self) -> &'static str {
        self.class_name
    }

    pub fn decodeLoc<C: FeatureCodec<Record = T>, S: CodecSource<C>>(
        codec: &mut C,
        source: &mut S,
    ) -> io::Result<Option<T>> {
        codec.decode(source)
    }
}
