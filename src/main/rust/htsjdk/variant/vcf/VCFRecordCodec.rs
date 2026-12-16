//! Headerless VCF records for SortingCollection. Streams are borrowed per
//! call as required by SortingCollectionCodec. A clone starts with empty
//! buffers and a fresh VCF 4.2 decoder, retaining only encoder settings.
//!
//! The sorting stream uses UTF-8 text, matching the reference JVM's default
//! charset. Output failures are reported to the caller to prevent data loss.
#![allow(non_snake_case)]

use super::{VCFCodec, VCFCodecError as Error, VCFEncoder, VCFHeader, VCFHeaderVersion};
use crate::htsjdk::{
    samtools::util::{decode_utf8, SortingCollectionCodec},
    variant::variantcontext::VariantContext,
};
use std::{
    io::{self, Read, Write},
    sync::Arc,
};

pub struct VCFRecordCodec {
    header: Arc<VCFHeader>,
    encoder: VCFEncoder,
    decoder: VCFCodec,
    buf: Box<[u8]>,
    start: usize,
    end: usize,
    skip_lf: bool,
}

impl VCFRecordCodec {
    pub fn new(header: impl Into<Arc<VCFHeader>>) -> Result<Self, Error> {
        Self::withMissingFields(header, false)
    }

    pub fn withMissingFields(
        header: impl Into<Arc<VCFHeader>>,
        allowMissingFieldsInHeader: bool,
    ) -> Result<Self, Error> {
        let header = header.into();
        let mut decoder = VCFCodec::new();
        decoder.setVCFHeader(header.clone(), VCFHeaderVersion::VCF4_2)?;
        let encoder = VCFEncoder::new(header.clone(), allowMissingFieldsInHeader, false);
        Ok(Self {
            header,
            encoder,
            decoder,
            buf: vec![0; 8192].into_boxed_slice(),
            start: 0,
            end: 0,
            skip_lf: false,
        })
    }

    fn read_line(&mut self, stream: &mut dyn Read) -> io::Result<Option<String>> {
        let mut line = Vec::new();
        loop {
            if self.start == self.end {
                let size = match stream.read(&mut self.buf) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                if size == 0 {
                    return Ok((!line.is_empty()).then(|| decode_utf8(line)));
                }
                self.start = 0;
                self.end = size;
            }
            if self.skip_lf {
                self.skip_lf = false;
                if self.buf[self.start] == b'\n' {
                    self.start += 1;
                    continue;
                }
            }
            let window = &self.buf[self.start..self.end];
            if let Some(n) = window.iter().position(|c| matches!(c, b'\r' | b'\n')) {
                self.skip_lf = window[n] == b'\r';
                line.extend_from_slice(&window[..n]);
                self.start += n + 1;
                return Ok(Some(decode_utf8(line)));
            }
            line.extend_from_slice(window);
            self.start = self.end;
        }
    }

    /// The typed decode overload preserves JVM class names for diagnostics.
    pub fn decodeRecord(&mut self, stream: &mut dyn Read) -> Result<Option<VariantContext>, Error> {
        let line = self.read_line(stream).map_err(|e| {
            Error::new(
                "htsjdk.samtools.util.RuntimeIOException",
                format!("Could not decode/read a VCF record for a sorting collection: {e}"),
            )
        })?;
        match line {
            None => Ok(None),
            Some(line) => self.decoder.decode(&line),
        }
    }
    pub fn encodeRecord(
        &self,
        value: &VariantContext,
        stream: &mut dyn Write,
    ) -> Result<(), Error> {
        let text = self.encoder.encode(value)?;
        writeln!(stream, "{text}")?;
        Ok(())
    }
}
impl Clone for VCFRecordCodec {
    fn clone(&self) -> Self {
        Self::withMissingFields(
            self.header.clone(),
            self.encoder.getAllowMissingFieldsInHeader(),
        )
        .expect("previously accepted immutable VCF header")
    }
}
impl SortingCollectionCodec<VariantContext> for VCFRecordCodec {
    fn setInputStream(&mut self, _stream: &mut dyn Read) -> io::Result<()> {
        self.start = 0;
        self.end = 0;
        self.skip_lf = false;
        Ok(())
    }
    fn encode(&mut self, value: &VariantContext, stream: &mut dyn Write) -> io::Result<()> {
        self.encodeRecord(value, stream).map_err(io::Error::other)
    }
    fn decode(&mut self, stream: &mut dyn Read) -> io::Result<Option<VariantContext>> {
        self.decodeRecord(stream).map_err(io::Error::other)
    }
}
