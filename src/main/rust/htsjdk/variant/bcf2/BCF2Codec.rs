/*
 * Copyright (c) 2012 The Broad Institute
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

//! HTSJDK's BCF 2.1 binary variant reader. The file header contains a
//! null-terminated VCF header. The genotype block stays available verbatim
//! until sample access or the need to sort sample names triggers decoding.
#![allow(non_snake_case)]
use super::{
    BCF2Decoder, BCF2Error as Error, BCF2FieldDecoder, BCF2GenotypeFieldDecoders,
    BCF2LazyGenotypesDecoder, BCF2Type as Type, BCF2Utils, BCFVersion,
};
use crate::htsjdk::{
    samtools::util::IOUtil,
    tribble::{
        readers::{LineIteratorImpl, PositionalBufferedStream, SynchronousLineReader},
        BinaryFeatureCodec, FeatureCodec, FeatureCodecHeader,
    },
    variant::{
        variantcontext::{
            Allele, VariantAttribute as Value, VariantAttributes, VariantContext,
            VariantContextBuilder as Builder, VariantContextError, VariantContextUtils,
        },
        vcf::{VCFCodec, VCFConstants as C, VCFHeader, VCFHeaderLineType},
    },
};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    sync::Arc,
};

/// The public LazyData payload from BCF2Codec. An encoder may copy
/// bytes directly only when the sample and field dictionaries agree.
#[derive(Debug, Clone)]
pub struct BCF2LazyData {
    pub header: Arc<VCFHeader>,
    pub nGenotypeFields: i32,
    pub bytes: Vec<u8>,
}
impl BCF2LazyData {
    pub fn new(header: impl Into<Arc<VCFHeader>>, nGenotypeFields: i32, bytes: Vec<u8>) -> Self {
        Self {
            header: header.into(),
            nGenotypeFields,
            bytes,
        }
    }
}
impl From<VariantContextError> for Error {
    fn from(e: VariantContextError) -> Self {
        Self::new(e.className(), e.getMessage().unwrap_or_default())
    }
}

#[derive(Default)]
pub struct BCF2Codec {
    version: Option<BCFVersion>,
    header: Option<Arc<VCFHeader>>,
    contig_names: Vec<String>,
    dictionary: Arc<[String]>,
    // Sample names belong to this header. Old lazy records retain their
    // own copy of the Arc when the codec advances to another header.
    sample_names: Arc<[Arc<str>]>,
    sample_offsets: Arc<HashMap<String, i32>>,
    sample_order: Arc<Vec<Option<String>>>,
    decoder: BCF2Decoder,
    fields: BCF2GenotypeFieldDecoders,
    record_no: i32,
    pos: i32,
}
impl BCF2Codec {
    pub const ALLOWED_MAJOR_VERSION: i32 = 2;
    pub const ALLOWED_MINOR_VERSION: i32 = 1;
    pub const ALLOWED_BCF_VERSION: BCFVersion =
        BCFVersion::new(Self::ALLOWED_MAJOR_VERSION, Self::ALLOWED_MINOR_VERSION);
    pub const SIZEOF_BCF_HEADER: i32 = 5;
    const MAX_HEADER_SIZE: i32 = 0x08000000;
    pub fn new() -> Self {
        Self::default()
    }
    pub fn getFeatureType(&self) -> &'static str {
        "htsjdk.variant.variantcontext.VariantContext"
    }
    /// Update the diagnostic state for an already validated reference span.
    #[doc(hidden)]
    pub fn advanceValidatedReference(&mut self, start: i32) {
        self.record_no = self.record_no.wrapping_add(1);
        self.pos = start;
    }
    pub fn getHeader(&self) -> Option<&VCFHeader> {
        self.header.as_deref()
    }
    pub fn getDictionaryString(&self, offset: i32) -> Result<&str, Error> {
        Self::lookup(&self.dictionary, offset)
    }
    pub fn getGenotypeFieldDecoder(&self, field: &str) -> BCF2FieldDecoder {
        self.fields.getDecoder(field)
    }
    fn error(&self, message: impl std::fmt::Display) -> Error {
        Error::tribble(format!(
            "{message}, at record {} with position {}:",
            self.record_no, self.pos
        ))
    }
    pub fn validateVersionCompatibility(
        &self,
        _supported: BCFVersion,
        actual: BCFVersion,
    ) -> Result<(), Error> {
        let version = self.version.unwrap_or(actual);
        if actual.getMajorVersion() != Self::ALLOWED_MAJOR_VERSION {
            return Err(self.error(format!(
                "BCF2Codec can only process BCF2 files, this file has major version {}",
                version.getMajorVersion()
            )));
        }
        if actual.getMinorVersion() != Self::ALLOWED_MINOR_VERSION {
            return Err(self.error(format!("BCF2Codec can only process BCF2 files with minor version = {} but this file has minor version {}",Self::ALLOWED_MINOR_VERSION,version.getMinorVersion())));
        }
        Ok(())
    }

    pub fn readHeader<R: Read>(
        &mut self,
        input: &mut PositionalBufferedStream<R>,
    ) -> Result<FeatureCodecHeader<Arc<VCFHeader>>, Error> {
        let io_error = |_: io::Error| Error::tribble("I/O error while reading BCF2 header");
        let mut signature = [0; 3];
        self.version = if input.readBytes(&mut signature).map_err(io_error)? == 3
            && &signature == BCFVersion::MAGIC_HEADER_START
        {
            Some(BCFVersion::new(
                input.read().map_err(io_error)?,
                input.read().map_err(io_error)?,
            ))
        } else {
            None
        };
        let version = self.version.ok_or_else(|| {
            self.error(
                "Input stream does not contain a BCF encoded file; BCF magic header info not found",
            )
        })?;
        self.validateVersionCompatibility(Self::ALLOWED_BCF_VERSION, version)?;
        let size = Type::INT32
            .read(input)
            .map_err(|_| Error::tribble("I/O error while reading BCF2 header"))?;
        if !(1..=Self::MAX_HEADER_SIZE).contains(&size) {
            return Err(self.error(format!(
                "BCF2 header has invalid length: {size} must be >= 0 and < {}",
                Self::MAX_HEADER_SIZE
            )));
        }
        let mut bytes = Vec::new();
        Read::take(&mut *input, size as u64)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if bytes.len() != size as usize {
            return Err(self.error(format!(
                "Couldn't read all of the bytes specified in the header length = {size}"
            )));
        }
        let mut lines = LineIteratorImpl::new(SynchronousLineReader::new(bytes.as_slice()));
        let header = VCFCodec::new()
            .readActualHeader(&mut lines)
            .map_err(|e| Error::new(e.className(), e.getMessage().unwrap_or_default()))?;
        self.header = Some(header.clone());
        self.sample_names = header
            .getGenotypeSamples()
            .iter()
            .map(|name| Arc::<str>::from(name.as_str()))
            .collect();
        // Offsets refer to BCF columns. Only name-ordered iteration uses
        // the header's separately sorted list.
        self.sample_offsets = Arc::new(header.getSampleNameToOffset().cloned().unwrap_or_default());
        self.sample_order = Arc::new(
            header
                .getSampleNamesInOrder()
                .unwrap_or_default()
                .iter()
                .cloned()
                .map(Some)
                .collect(),
        );
        let contigs = header.getContigLines();
        if contigs.is_empty() {
            return Err(self.error("Didn't find any contig lines in BCF2 file header"));
        }
        self.contig_names.clear();
        for line in contigs {
            if line.getID().is_empty() {
                return Err(self.error(format!("found a contig with an invalid ID {line}")));
            }
            self.contig_names.push(line.getID().to_owned());
        }
        self.dictionary = BCF2Utils::makeDictionary(&header).into();
        if self.dictionary.is_empty() {
            return Err(self.error("Dictionary header element was absent or empty"));
        }
        self.fields = BCF2GenotypeFieldDecoders::new(&header);
        FeatureCodecHeader::new(Some(header), input.getPosition()).map_err(Error::argument)
    }

    pub fn canDecode(&self, path: &str) -> bool {
        let Ok(path) = IOUtil::getPath(path) else {
            return false;
        };
        File::open(path)
            .ok()
            .and_then(|mut f| BCFVersion::readBCFVersion(&mut f).ok().flatten())
            .is_some_and(|version| version.getMajorVersion() == Self::ALLOWED_MAJOR_VERSION)
    }
    /// Probe and restore the original mark of a seekable stream.
    pub fn tryReadBCFVersion(input: &mut (impl Read + Seek)) -> io::Result<Option<BCFVersion>> {
        let start = input.stream_position()?;
        let version = BCFVersion::readBCFVersion(input);
        input.seek(SeekFrom::Start(start))?;
        version
    }
    pub(super) fn lookup(values: &[String], index: i32) -> Result<&str, Error> {
        values
            .get(index as usize)
            .map(String::as_str)
            .ok_or_else(|| {
                Error::new(
                    "java.lang.IndexOutOfBoundsException",
                    format!("Index {index} out of bounds for length {}", values.len()),
                )
            })
    }
    fn cast(value: &Value, expected: &str) -> Error {
        let observed = match value {
            Value::String(_) => "java.lang.String",
            Value::Double(_) => "java.lang.Double",
            Value::Integer(_) => "java.lang.Integer",
            Value::List(_) => "java.util.ArrayList",
            _ => "java.lang.Object",
        };
        Error::new("java.lang.ClassCastException",format!("class {observed} cannot be cast to class {expected} ({observed} and {expected} are in module java.base of loader 'bootstrap')"))
    }
    pub(super) fn decode_offset(decoder: &mut BCF2Decoder) -> Result<i32, Error> {
        match decoder.decodeTypedValue()?{
            Value::Integer(index)=>Ok(index),
            Value::Null=>Err(Error::null("Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"htsjdk.variant.bcf2.BCF2Decoder.decodeTypedValue()\" is null")),
            other=>Err(Self::cast(&other,"java.lang.Integer")),
        }
    }
    fn string(&mut self) -> Result<Option<String>, Error> {
        match self.decoder.decodeTypedValue()? {
            Value::Null => Ok(None),
            Value::String(text) => Ok(Some(text)),
            other => Err(Self::cast(&other, "java.lang.String")),
        }
    }
    pub fn decodeLoc<R: Read>(
        &mut self,
        input: &mut PositionalBufferedStream<R>,
    ) -> Result<VariantContext, Error> {
        self.decode(input)
    }
    pub fn decode<R: Read>(
        &mut self,
        input: &mut PositionalBufferedStream<R>,
    ) -> Result<VariantContext, Error> {
        self.record_no = self.record_no.wrapping_add(1);
        let mut builder = Builder::new();
        let size_error = |_: Error| Error::tribble("Failed to read BCF file");
        let sites_size = self.decoder.readBlockSize(input).map_err(size_error)?;
        let genotype_size = self.decoder.readBlockSize(input).map_err(size_error)?;
        self.decoder.readNextBlock(sites_size, input)?;
        let contig = self.decoder.decodeInt(Type::INT32)?;
        builder.chr(Self::lookup(&self.contig_names, contig)?);
        self.pos = self.decoder.decodeInt(Type::INT32)?.wrapping_add(1);
        let len = self.decoder.decodeInt(Type::INT32)?;
        builder
            .start(i64::from(self.pos))
            .stop(i64::from(self.pos.wrapping_add(len).wrapping_sub(1)));
        if let Value::Double(qual) = self.decoder.decodeSingleValue(Type::FLOAT)? {
            builder.log10PError(qual / -10.0);
        }
        let allele_info = self.decoder.decodeInt(Type::INT32)?;
        let format_samples = self.decoder.decodeInt(Type::INT32)?;
        let n_alleles = allele_info >> 16;
        let n_info = allele_info & 0xffff;
        let n_fields = format_samples >> 24;
        // HTSJDK 5 uses a 20-bit sample mask.
        let samples = format_samples & 0x000f_ffff;
        let header = self
            .header
            .clone()
            .ok_or_else(|| self.error("BCF header has not been read"))?;
        if header.getNGenotypeSamples() != samples {
            return Err(self.error(format!("Reading BCF2 files with different numbers of samples per record is not currently supported.  Saw {} samples in header but have a record with {samples} samples",header.getNGenotypeSamples())));
        }
        if let Some(id) = self.string()? {
            builder.id(id.as_str());
        } else {
            builder.noID();
        }
        if n_alleles < 0 {
            return Err(Error::argument(format!("Illegal Capacity: {n_alleles}")));
        }
        let mut alleles = Vec::with_capacity(n_alleles as usize);
        for index in 0..n_alleles {
            let text = self.string()?;
            let allele = Allele::createOptional(text.as_deref().map(str::as_bytes), index == 0)
                .map_err(|e| Error::new(e.className(), e.getMessage()))?;
            alleles.push(allele);
        }
        builder.alleles(alleles.clone());
        self.decode_filter(&mut builder)?;
        let mut attributes = VariantAttributes::with_capacity(n_info as usize);
        let mut keys = Vec::with_capacity(n_info as usize);
        for _ in 0..n_info {
            let index = Self::decode_offset(&mut self.decoder)?;
            let key = Self::lookup(&self.dictionary, index)?;
            let value = self.decoder.decodeTypedValue()?;
            let field = VariantContextUtils::getMetaDataForField(&header, key)?;
            let value = if field.getType() == VCFHeaderLineType::Flag {
                Value::Boolean(true)
            } else {
                value
            };
            if attributes.insert(key.to_owned(), value).is_none() {
                keys.push(key.to_owned());
            }
        }
        builder.decoded_attributes(attributes, keys, n_info as usize);
        if n_fields < 0 || !alleles.first().is_some_and(Allele::isReference) {
            return Err(self.error(format!("Sites info is malformed: nFormatFields = {n_fields}, nSamples = {samples}, alleles = {}",Value::Alleles(alleles))));
        }
        self.decoder.readNextBlock(genotype_size, input)?;
        if samples > 0 {
            let parser = BCF2LazyGenotypesDecoder::new(
                header.clone(),
                self.dictionary.clone(),
                self.sample_names.clone(),
                alleles,
                samples,
                n_fields,
            );
            let raw = BCF2LazyData::new(header, n_fields, self.decoder.takeRecordBytes());
            let context = parser
                .into_context(raw, self.sample_offsets.clone(), self.sample_order.clone())
                .map_err(VariantContextError::from)?;
            builder.genotypesNoValidation(context);
        }
        builder.fullyDecoded(true);
        Ok(builder.makeOwned()?)
    }

    fn decode_filter(&mut self, builder: &mut Builder) -> Result<(), Error> {
        match self.decoder.decodeTypedValue()? {
            Value::Null => {
                builder.unfiltered();
            }
            Value::Integer(offset) => {
                let name = self.getDictionaryString(offset)?;
                if name == C::PASSES_FILTERS_v4 {
                    builder.passFilters();
                } else {
                    builder.filter(name)?;
                }
            }
            Value::List(filters) => {
                for filter in filters {
                    let Value::Integer(offset) = filter else {
                        return Err(Self::cast(&filter, "java.lang.Integer"));
                    };
                    builder.filter(self.getDictionaryString(offset)?)?;
                }
            }
            other => return Err(Self::cast(&other, "java.util.List")),
        }
        Ok(())
    }
}
impl FeatureCodec for BCF2Codec {
    type Record = VariantContext;
    type Header = Arc<VCFHeader>;
    type Source<R: Read> = PositionalBufferedStream<R>;
    type IndexableSource<R: Read> = PositionalBufferedStream<R>;
    fn canDecode(&self, path: &str) -> bool {
        Self::canDecode(self, path)
    }
    fn getFeatureType(&self) -> &'static str {
        Self::getFeatureType(self)
    }
}
impl BinaryFeatureCodec for BCF2Codec {
    fn decodeBinary<R: Read>(
        &mut self,
        source: &mut PositionalBufferedStream<R>,
    ) -> io::Result<Option<Self::Record>> {
        self.decode(source).map(Some).map_err(io::Error::other)
    }
    fn readBinaryHeader<R: Read>(
        &mut self,
        source: &mut PositionalBufferedStream<R>,
    ) -> io::Result<FeatureCodecHeader<Self::Header>> {
        self.readHeader(source).map_err(io::Error::other)
    }
}
