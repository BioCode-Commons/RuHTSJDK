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
    projection: Option<super::VCFProjectedInfo>,
    checked_keys: Option<Arc<super::VCFSiteInfo>>,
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
        let reader_header = decoder.setVCFHeader(header.clone(), VCFHeaderVersion::VCF4_2)?;
        let projection = if reader_header.hasGenotypingData() {
            super::VCFProjectedInfo::new(reader_header)
        } else {
            None
        };
        let encoder = VCFEncoder::new(header.clone(), allowMissingFieldsInHeader, false);
        Ok(Self {
            header,
            encoder,
            decoder,
            projection,
            checked_keys: None,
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
            if let Some(n) = memchr::memchr2(b'\r', b'\n', window) {
                self.skip_lf = window[n] == b'\r';
                line.extend_from_slice(&window[..n]);
                self.start += n + 1;
                return Ok(Some(decode_utf8(line)));
            }
            line.extend_from_slice(window);
            self.start = self.end;
        }
    }

    fn input_line(&mut self, stream: &mut dyn Read) -> Result<Option<String>, Error> {
        self.read_line(stream).map_err(|e| {
            Error::new(
                "htsjdk.samtools.util.RuntimeIOException",
                format!("Could not decode/read a VCF record for a sorting collection: {e}"),
            )
        })
    }

    /// The typed decode overload preserves JVM class names for diagnostics.
    pub fn decodeRecord(&mut self, stream: &mut dyn Read) -> Result<Option<VariantContext>, Error> {
        match self.input_line(stream)? {
            None => Ok(None),
            Some(line) => self.decoder.decode(&line),
        }
    }

    /// Preserve diagnostic line numbers when reading the next exceptional
    /// row after a span of canonical sites. The parser has a fixed header.
    #[doc(hidden)]
    pub fn decodeAfterPlainSites(
        &mut self,
        count: usize,
        stream: &mut dyn Read,
    ) -> Result<Option<super::VCFSiteRecord>, Error> {
        for _ in 0..count {
            self.decoder.advanceValidatedReference();
        }
        self.decodeSiteRecord(stream)
    }
    pub fn decodeSiteRecord(
        &mut self,
        stream: &mut dyn Read,
    ) -> Result<Option<super::VCFSiteRecord>, Error> {
        let Some(mut line) = self.input_line(stream)? else {
            return Ok(None);
        };
        if let Some(site) = self.decoder.take_plain_site(&mut line) {
            return Ok(Some(site));
        }
        if let Some(site) = self
            .projection
            .as_mut()
            .and_then(|plan| plan.keep_calls(&mut self.decoder, &line))
        {
            return Ok(Some(site));
        }
        Ok(self
            .decoder
            .decode(&line)?
            .map(super::VCFSiteRecord::parsed))
    }
    /// Write a canonical GT block directly only when its sample names and
    /// scalar declarations still agree with the merged header. Otherwise
    /// invoke the same materializing encoder used by the other sort records.
    pub fn encodeSiteRecord(
        &mut self,
        value: &super::VCFSiteRecord,
        stream: &mut dyn Write,
    ) -> io::Result<()> {
        use super::VCFSiteRecord::{Parsed, Plain};
        match value {
            Parsed(vc) => self.encode(vc, stream),
            Plain(site)
                if !self.header.hasGenotypingData()
                    && site.info_keys().is_none_or(|keys| !keys.canonical()) =>
            {
                writeln!(stream, "{}", site.text())
            }
            Plain(site) => {
                if !site.compatible_samples(&self.header) {
                    return self.encode(&site.materialize()?, stream);
                }
                if let Some(keys) = site.info_keys().filter(|keys| {
                    self.checked_keys.as_ref().is_none_or(|cached| {
                        !Arc::ptr_eq(keys, cached) && !cached.same_declarations(keys)
                    })
                }) {
                    if !keys.compatible(&self.header) {
                        return self.encode(&site.materialize()?, stream);
                    }
                    self.checked_keys = Some(Arc::clone(keys));
                }
                writeln!(stream, "{}", site.text())
                    .map_err(Error::from)
                    .map_err(io::Error::other)
            }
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
