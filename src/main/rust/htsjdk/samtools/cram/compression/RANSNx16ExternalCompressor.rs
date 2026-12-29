//! Shared Nx16 rANS encoder and decoder with a fixed flag word.
#![allow(non_snake_case)]
use super::super::structure::{block::BlockCompressionMethod as Method, CRAMCodecModelContext};
use super::{
    rans::{RANSNx16Decode, RANSNx16Encode, RANSNx16Params},
    ExternalCompressor,
};
use std::{
    borrow::Cow,
    cell::RefCell,
    fmt,
    io::{self, ErrorKind},
    rc::Rc,
};

#[derive(Default)]
pub struct RANSNx16ExternalCompressor {
    flags: i32,
    encoder: Rc<RefCell<RANSNx16Encode>>,
    decoder: Rc<RefCell<RANSNx16Decode>>,
}
impl RANSNx16ExternalCompressor {
    pub fn new(encoder: Rc<RefCell<RANSNx16Encode>>, decoder: Rc<RefCell<RANSNx16Decode>>) -> Self {
        Self::withFlags(0, encoder, decoder)
    }

    pub fn withFlags(
        flags: i32,
        encoder: Rc<RefCell<RANSNx16Encode>>,
        decoder: Rc<RefCell<RANSNx16Decode>>,
    ) -> Self {
        Self {
            flags,
            encoder,
            decoder,
        }
    }
}
impl ExternalCompressor for RANSNx16ExternalCompressor {
    fn compress<'a>(
        &self,
        data: &'a [u8],
        _context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<Cow<'a, [u8]>> {
        self.encoder
            .try_borrow_mut()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?
            .compress(data, RANSNx16Params::new(self.flags))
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
        Ok(Method::RANSNx16)
    }
    fn codec(&self) -> Option<(Method, i32)> {
        Some((Method::RANSNx16, self.flags))
    }
    fn comparison_arg(&self) -> Option<i32> {
        Some(self.flags)
    }
    fn hashCode(&self) -> i32 {
        (31 + Method::RANSNx16.hashCode())
            .wrapping_mul(31)
            .wrapping_add(self.flags)
    }
}
impl fmt::Display for RANSNx16ExternalCompressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({:x})", Method::RANSNx16, self.flags)
    }
}
