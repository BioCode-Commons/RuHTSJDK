//! Name-tokenizer block adapter. The default stream uses rANS and NUL
//! terminators. Decoding honors the arithmetic flag stored in the header.
#![allow(non_snake_case)]
use super::super::ExternalCompressor;
use super::{NameTokenisationDecode, NameTokenisationEncode};
use crate::htsjdk::samtools::cram::structure::{
    block::BlockCompressionMethod as Method, CRAMCodecModelContext,
};
use std::{
    borrow::Cow,
    cell::RefCell,
    fmt,
    io::{self, ErrorKind},
};

#[derive(Default)]
pub struct NameTokeniserExternalCompressor {
    encoder: RefCell<NameTokenisationEncode>,
    decoder: RefCell<NameTokenisationDecode>,
}
impl NameTokeniserExternalCompressor {
    pub fn new(encoder: NameTokenisationEncode, decoder: NameTokenisationDecode) -> Self {
        Self {
            encoder: RefCell::new(encoder),
            decoder: RefCell::new(decoder),
        }
    }
}
impl ExternalCompressor for NameTokeniserExternalCompressor {
    fn compress<'a>(
        &self,
        data: &'a [u8],
        _context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<Cow<'a, [u8]>> {
        self.encoder
            .try_borrow_mut()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?
            .compress(data, false, NameTokenisationDecode::NAME_SEPARATOR)
            .map(Cow::Owned)
    }
    fn uncompress<'a>(&self, data: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
        self.decoder
            .try_borrow_mut()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?
            .uncompress(data, NameTokenisationDecode::NAME_SEPARATOR)
            .map(Cow::Owned)
    }
    fn getMethod(&self) -> io::Result<Method> {
        Ok(Method::NAME_TOKENISER)
    }
}
impl fmt::Display for NameTokeniserExternalCompressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Method::NAME_TOKENISER, f)
    }
}
