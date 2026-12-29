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

//! Shared 4x8 rANS encoder and decoder with a fixed order.
#![allow(non_snake_case)]
use super::super::structure::{block::BlockCompressionMethod as Method, CRAMCodecModelContext};
use super::{
    rans::{RANS4x8Decode, RANS4x8Encode, RANS4x8Params, RANSOrder},
    ExternalCompressor,
};
use std::{
    borrow::Cow,
    cell::RefCell,
    fmt,
    io::{self, ErrorKind},
    rc::Rc,
};

impl Default for RANS4x8ExternalCompressor {
    fn default() -> Self {
        Self::new(Default::default(), Default::default())
    }
}
pub struct RANS4x8ExternalCompressor {
    order: RANSOrder,
    encoder: Rc<RefCell<RANS4x8Encode>>,
    decoder: Rc<RefCell<RANS4x8Decode>>,
}
impl RANS4x8ExternalCompressor {
    pub fn new(encoder: Rc<RefCell<RANS4x8Encode>>, decoder: Rc<RefCell<RANS4x8Decode>>) -> Self {
        Self::withOrder(RANSOrder::ZERO, encoder, decoder)
    }
    pub fn withOrderInt(
        order: i32,
        encoder: Rc<RefCell<RANS4x8Encode>>,
        decoder: Rc<RefCell<RANS4x8Decode>>,
    ) -> io::Result<Self> {
        let order =
            RANSOrder::fromInt(order).map_err(|s| io::Error::new(ErrorKind::InvalidInput, s))?;
        Ok(Self::withOrder(order, encoder, decoder))
    }
    pub fn withOrder(
        order: RANSOrder,
        encoder: Rc<RefCell<RANS4x8Encode>>,
        decoder: Rc<RefCell<RANS4x8Decode>>,
    ) -> Self {
        Self {
            order,
            encoder,
            decoder,
        }
    }
}
impl ExternalCompressor for RANS4x8ExternalCompressor {
    fn compress<'a>(
        &self,
        data: &'a [u8],
        _context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<Cow<'a, [u8]>> {
        self.encoder
            .try_borrow_mut()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?
            .compress(data, RANS4x8Params::new(self.order))
            .map(Cow::Owned)
    }
    fn uncompress<'a>(&self, data: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
        self.decoder
            .try_borrow_mut()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?
            .uncompress(data)
            .map(Cow::Owned)
    }
    fn getMethod(&self) -> io::Result<Method> {
        Ok(Method::RANS)
    }
    fn codec(&self) -> Option<(Method, i32)> {
        Some((Method::RANS, self.order.ordinal()))
    }
    fn comparison_arg(&self) -> Option<i32> {
        Some(self.order.ordinal())
    }
    fn hashCode(&self) -> i32 {
        (31 + Method::RANS.hashCode())
            .wrapping_mul(31)
            .wrapping_add(self.order.hashCode())
    }
}
impl fmt::Display for RANS4x8ExternalCompressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({})", Method::RANS, self.order)
    }
}
