//! A core codec borrows each configured bit stream. The caller remains
//! responsible for flushing the output after the last symbol.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::cram::io::{BitInputStream, BitOutputStream};
use std::io::{self, ErrorKind};

pub struct CoreCodec<'a> {
    input: Option<&'a mut dyn BitInputStream>,
    output: Option<&'a mut dyn BitOutputStream>,
}
impl<'a> CoreCodec<'a> {
    pub fn new(
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
    ) -> Self {
        Self { input, output }
    }
    pub(super) fn input(&mut self, op: &str) -> io::Result<&mut (dyn BitInputStream + 'a)> {
        self.input.as_deref_mut().ok_or_else(||io::Error::new(
            ErrorKind::InvalidInput,
            format!("Cannot invoke \"htsjdk.samtools.cram.io.BitInputStream.{op}\" because \"this.coreBlockInputStream\" is null")
        ))
    }
    pub(super) fn output(&mut self, op: &str) -> io::Result<&mut (dyn BitOutputStream + 'a)> {
        self.output.as_deref_mut().ok_or_else(||io::Error::new(
            ErrorKind::InvalidInput,
            format!("Cannot invoke \"htsjdk.samtools.cram.io.BitOutputStream.{op}\" because \"this.coreBlockOutputStream\" is null")
        ))
    }
}
