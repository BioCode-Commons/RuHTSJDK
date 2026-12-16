/*
 * Copyright (c) 2019 The Broad Institute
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

//! Per-thread CRAM compressor reuse. Each rANS family shares one encoder
//! and one decoder between its parameter-specific compressor handles.
#![allow(non_snake_case)]
use super::super::compression::{
    rans::{RANS4x8Decode, RANS4x8Encode, RANSNx16Decode, RANSNx16Encode},
    ExternalCompressor, RANS4x8ExternalCompressor, RANSNx16ExternalCompressor,
};
use super::block::BlockCompressionMethod as Method;
use std::{cell::RefCell, collections::HashMap, io, rc::Rc};

#[derive(Default)]
pub struct CompressorCache {
    codecs: HashMap<(Method, i32), Rc<dyn ExternalCompressor>>,
    encode4: Option<Rc<RefCell<RANS4x8Encode>>>,
    decode4: Option<Rc<RefCell<RANS4x8Decode>>>,
    encode_n: Option<Rc<RefCell<RANSNx16Encode>>>,
    decode_n: Option<Rc<RefCell<RANSNx16Decode>>>,
}
impl CompressorCache {
    pub fn new() -> Self {
        Self::default()
    }
    /// Only rANS treats an omitted argument and an explicit zero as the
    /// same cache entry. Other keys retain the exact requested argument.
    pub fn getCompressorForMethod(
        &mut self,
        method: Method,
        arg: i32,
    ) -> io::Result<Rc<dyn ExternalCompressor>> {
        let arg = if matches!(method, Method::RANS | Method::RANSNx16)
            && arg == <dyn ExternalCompressor>::NO_COMPRESSION_ARG
        {
            0
        } else {
            arg
        };
        if let Some(codec) = self.codecs.get(&(method, arg)) {
            return Ok(Rc::clone(codec));
        }
        let codec: Rc<dyn ExternalCompressor> = match method {
            Method::RANS => Rc::new(RANS4x8ExternalCompressor::withOrderInt(
                arg,
                Rc::clone(self.encode4.get_or_insert_default()),
                Rc::clone(self.decode4.get_or_insert_default()),
            )?),
            Method::RANSNx16 => Rc::new(RANSNx16ExternalCompressor::withFlags(
                arg,
                Rc::clone(self.encode_n.get_or_insert_default()),
                Rc::clone(self.decode_n.get_or_insert_default()),
            )),
            _ => <dyn ExternalCompressor>::getCompressorForMethod(method, arg)?,
        };
        self.codecs.insert((method, arg), Rc::clone(&codec));
        Ok(codec)
    }
}
