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
        lines_ahead::{Batches, FIRST},
        readers::{LineIteratorImpl, PositionalBufferedStream, SynchronousLineReader},
        BinaryFeatureCodec, BufferedScan, FeatureCodec, FeatureCodecHeader, TribbleException,
    },
    variant::{
        variantcontext::{
            Allele, LazyGenotypesContext, VariantAttribute as Value, VariantAttributes,
            VariantContext, VariantContextBuilder as Builder, VariantContextError,
            VariantContextUtils,
        },
        vcf::{VCFCodec, VCFConstants as C, VCFHeader, VCFHeaderLineType},
    },
};
use std::{
    cell::Cell,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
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

// Equivalence: EQH-BCF-READ
/// One entry per BCF dictionary number. A FILTER can be legal as a name
/// but have no metadata for INFO. Report that only after reading its value.
#[derive(Debug)]
pub(super) struct Field {
    pub(super) name: Arc<str>,
    flag: Option<bool>,
    end: bool,
}

/// The fields by number, and how many records needed the entries of INFO.
#[derive(Debug, Default)]
pub(super) struct Dictionary {
    fields: Vec<Field>,
    info: AtomicUsize,
}
impl From<Vec<Field>> for Dictionary {
    fn from(fields: Vec<Field>) -> Self {
        Self {
            fields,
            info: AtomicUsize::default(),
        }
    }
}
impl std::ops::Deref for Dictionary {
    type Target = [Field];
    fn deref(&self) -> &[Field] {
        &self.fields
    }
}

/// An ordinary, fully present typed value. For every uncertain encoding,
/// including negative sizes and short arrays, use the original byte decoder.
#[inline]
pub(super) fn typed(bytes: &mut &[u8], samples: usize) -> Option<(Type, usize)> {
    let (&descriptor, mut rest) = bytes.split_first()?;
    let ty = BCF2Utils::decodeType(descriptor).ok()??;
    if ty.isMissingType() {
        return None;
    }
    let count = if BCF2Utils::sizeIsOverflow(descriptor) {
        number(&mut rest)?
    } else {
        BCF2Utils::decodeSize(descriptor) as usize
    };
    let size = count
        .checked_mul(ty.getSizeInBytes() as usize)?
        .checked_mul(samples)?;
    *bytes = rest.get(size..)?;
    Some((ty, count))
}

/// Single nonnegative integer, including the descriptor.
pub(super) fn number(bytes: &mut &[u8]) -> Option<usize> {
    let (value, rest) = match *bytes {
        [0x11, a, rest @ ..] => (i32::from(*a as i8), rest),
        [0x12, a, b, rest @ ..] => (i32::from(i16::from_le_bytes([*a, *b])), rest),
        [0x13, a, b, c, d, rest @ ..] => (i32::from_le_bytes([*a, *b, *c, *d]), rest),
        _ => return None,
    };
    *bytes = rest;
    value.try_into().ok()
}

pub(crate) enum InfoValue<'a> {
    Joined(&'a str),
    Decoded(Value),
}

/// The INFO block of a record. It is no larger than what is kept of a line of VCF.
#[derive(Clone)]
pub(crate) struct CheckedInfo {
    bytes: Box<[u8]>,
    dictionary: Arc<Dictionary>,
}

impl CheckedInfo {
    // Equivalence: EQH-BCF-READ
    /// Before the genotype block, prove that the eager INFO loop succeeds.
    /// END participates in builder validation, so decode those records eagerly.
    fn check(bytes: &[u8], dictionary: &Arc<Dictionary>, count: usize) -> Option<Self> {
        // Avoid keeping or copying an arbitrarily large second representation.
        if bytes.len() > 64 * 1024 {
            return None;
        }
        let mut rest = bytes;
        for _ in 0..count {
            let field = dictionary.get(number(&mut rest)?)?;
            typed(&mut rest, 1)?;
            field.flag?;
            if field.end {
                return None;
            }
        }
        Some(Self {
            bytes: bytes[..bytes.len() - rest.len()].into(),
            dictionary: Arc::clone(dictionary),
        })
    }

    /// The number of entries, with repeated keys.
    pub(crate) fn len(&self) -> usize {
        let mut rest = &self.bytes[..];
        let entry = || (number(&mut rest).is_some() && typed(&mut rest, 1).is_some()).then_some(());
        std::iter::from_fn(entry).count()
    }

    // Equivalence: EQH-BCF-READ
    /// Replay the checked bytes in insertion order. The text shortcut is only
    /// for lists whose split and subsequent comma join are exact inverses.
    pub(crate) fn visit(&self, mut put: impl FnMut(&Arc<str>, InfoValue<'_>)) {
        self.dictionary.info.fetch_add(1, Ordering::Relaxed);
        let mut decoder = BCF2Decoder::fromRecordBytes(self.bytes.to_vec());
        while !decoder.remaining().is_empty() {
            let offset = BCF2Codec::decode_offset(&mut decoder).expect("checked INFO key");
            let field = &self.dictionary[offset as usize];
            let descriptor = decoder.readTypeDescriptor().expect("checked descriptor");
            let size = decoder
                .decodeNumberOfElements(descriptor)
                .expect("checked size");
            if !field.flag.unwrap() && descriptor & 15 == Type::CHAR.getID() as u8 && size > 0 {
                let bytes = &decoder.remaining()[..size as usize];
                if let Some(list) = bytes.strip_prefix(b",") {
                    if !list.ends_with(b",") && list.contains(&b',') && !list.contains(&0) {
                        if let Ok(text) = std::str::from_utf8(list) {
                            put(&field.name, InfoValue::Joined(text));
                            decoder.advance(size as usize);
                            continue;
                        }
                    }
                }
            }
            let value = decoder
                .decodeTypedValueWithSize(descriptor, size)
                .expect("checked INFO value");
            put(
                &field.name,
                InfoValue::Decoded(if field.flag.unwrap() {
                    Value::Boolean(true)
                } else {
                    value
                }),
            );
        }
    }
}

#[derive(Default)]
pub struct BCF2Codec {
    version: Option<BCFVersion>,
    header: Option<Arc<VCFHeader>>,
    contig_names: Arc<[Arc<str>]>,
    dictionary: Arc<Dictionary>,
    samples: Arc<super::bcf2_lazy_genotypes_decoder::Samples>,
    calls: Arc<AtomicUsize>,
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
    pub fn getHeader(&self) -> Option<&VCFHeader> {
        self.header.as_deref()
    }
    pub fn getDictionaryString(&self, offset: i32) -> Result<&str, Error> {
        Ok(&Self::lookup(&self.dictionary, offset)?.name)
    }
    pub fn getGenotypeFieldDecoder(&self, field: &str) -> BCF2FieldDecoder {
        self.fields.getDecoder(field)
    }
    /// Count a record that the caller has read and checked itself.
    #[doc(hidden)]
    pub fn advanceValidatedReference(&mut self, start: i32) {
        self.record_no = self.record_no.wrapping_add(1);
        self.pos = start;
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
        self.install_header(&header)?;
        FeatureCodecHeader::new(Some(header), input.getPosition()).map_err(Error::argument)
    }

    fn install_header(&mut self, header: &Arc<VCFHeader>) -> Result<(), Error> {
        let fields = |names: &mut dyn Iterator<Item = Arc<str>>| {
            let field = |name: Arc<str>| Field {
                flag: VariantContextUtils::getMetaDataForField(header, &name)
                    .ok()
                    .map(|line| line.getType() == VCFHeaderLineType::Flag),
                end: *name == *C::END_KEY,
                name,
            };
            Arc::new(Dictionary::from(names.map(field).collect::<Vec<_>>()))
        };
        self.header = Some(header.clone());
        self.samples = Arc::new(super::bcf2_lazy_genotypes_decoder::Samples::new(header));
        // If this header has no usable contigs, the names of the last dictionary stay, with the
        // types of this header.
        self.dictionary = fields(&mut self.dictionary.iter().map(|field| field.name.clone()));
        let contigs = header.getContigLines();
        if contigs.is_empty() {
            return Err(self.error("Didn't find any contig lines in BCF2 file header"));
        }
        let mut contig_names = Vec::with_capacity(contigs.len());
        for line in contigs {
            if line.getID().is_empty() {
                return Err(self.error(format!("found a contig with an invalid ID {line}")));
            }
            contig_names.push(Arc::from(line.getID()));
        }
        self.contig_names = contig_names.into();
        self.dictionary = fields(&mut BCF2Utils::makeDictionary(header).into_iter().map(Arc::from));
        if self.dictionary.is_empty() {
            return Err(self.error("Dictionary header element was absent or empty"));
        }
        self.fields = BCF2GenotypeFieldDecoders::new(header);
        Ok(())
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
    pub(super) fn lookup<T>(values: &[T], index: i32) -> Result<&T, Error> {
        values.get(index as usize).ok_or_else(|| {
            Error::new(
                "java.lang.IndexOutOfBoundsException",
                format!("Index {index} out of bounds for length {}", values.len()),
            )
        })
    }
    fn cast(value: &Value, expected: &str) -> Error {
        let observed = value.java_class();
        Error::new("java.lang.ClassCastException",format!("class {observed} cannot be cast to class {expected} ({observed} and {expected} are in module java.base of loader 'bootstrap')"))
    }
    pub(super) fn decode_offset(decoder: &mut BCF2Decoder) -> Result<i32, Error> {
        if let [0x11, index, ..] = decoder.remaining() {
            let index = *index as i8;
            if index != i8::MIN {
                decoder.advance(2);
                return Ok(i32::from(index));
            }
        }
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
        self.decode_blocks(input, None)
    }

    // Equivalence: EQH-BCF-READ
    fn decode_blocks(
        &mut self,
        input: &mut impl Read,
        ahead: Option<Needed>,
    ) -> Result<VariantContext, Error> {
        #[cfg(test)]
        if ahead.is_some() {
            assert!(crate::htsjdk::samtools::util::parallelism::in_job());
        }
        let genotype_size = self.read_site(input)?;
        self.decode_site(input, genotype_size, ahead)
    }

    // Equivalence: EQH-BCF-READ
    /// Read the sizes of both blocks and the block of the site. This gives the size of the
    /// genotype block, which is next in the input.
    fn read_site(&mut self, input: &mut impl Read) -> Result<i32, Error> {
        self.record_no = self.record_no.wrapping_add(1);
        let size_error = |_: Error| Error::tribble("Failed to read BCF file");
        let sites_size = self.decoder.readBlockSize(input).map_err(size_error)?;
        let genotype_size = self.decoder.readBlockSize(input).map_err(size_error)?;
        self.decoder.readNextBlock(sites_size, input)?;
        Ok(genotype_size)
    }

    // Equivalence: EQH-BCF-READ
    /// Decode the site in the decoder. It reads the genotype block when the site is decoded.
    fn decode_site(
        &mut self,
        input: &mut impl Read,
        genotype_size: i32,
        ahead: Option<Needed>,
    ) -> Result<VariantContext, Error> {
        let mut builder = Builder::new();
        let contig = self.decoder.decodeInt(Type::INT32)?;
        builder.shared_names(None, Self::lookup(&self.contig_names, contig)?.clone());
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
        if self.decoder.remaining().starts_with(b"\x17.") {
            self.decoder.advance(2); // The builder already has the empty ID.
        } else if let Some(id) = self.string()? {
            builder.id(id.as_str());
        }
        if n_alleles < 0 {
            return Err(Error::argument(format!("Illegal Capacity: {n_alleles}")));
        }
        let mut alleles = Vec::with_capacity(n_alleles as usize);
        for index in 0..n_alleles {
            let allele = match self.decoder.remaining() {
                [0x17, base, ..] if base.is_ascii_alphabetic() => {
                    let base = *base;
                    self.decoder.advance(2);
                    Allele::createByte(base, index == 0)
                }
                _ => {
                    let text = self.string()?.ok_or_else(|| {
                        Error::null("Cannot invoke \"String.getBytes()\" because \"bases\" is null")
                    })?;
                    Allele::create(text, index == 0)
                }
            }
            .map_err(|e| Error::new(e.className(), e.getMessage()))?;
            alleles.push(allele);
        }

        if ahead.is_some() && !alleles.is_empty() {
            // A builder diagnostic can print the entire record, expanding
            // arbitrary INFO lists and dictionary strings. Leave it to the caller.
            let stop = self.pos.wrapping_add(len).wrapping_sub(1);
            if alleles.iter().any(Allele::isNoCall)
                || i64::from(stop) - i64::from(self.pos) + 1 != i64::from(alleles[0].length())
            {
                return Err(Error::argument("requires synchronous allele validation"));
            }
        }
        self.decode_filter(&mut builder)?;
        let attributes = if n_info == 0 {
            VariantAttributes::new()
        } else if let Some(info) =
            CheckedInfo::check(self.decoder.remaining(), &self.dictionary, n_info as usize)
        {
            let expanded = ahead.is_some_and(|needed| needed.info) && info.bytes.len() <= SHORT;
            let attributes = VariantAttributes::from_bcf(info);
            if expanded {
                attributes.split_ahead();
            }
            attributes
        } else {
            if ahead.is_some() {
                return Err(Error::argument("requires synchronous INFO decoding"));
            }
            let mut attributes = VariantAttributes::with_capacity(n_info as usize);
            for _ in 0..n_info {
                let index = Self::decode_offset(&mut self.decoder)?;
                let key = Self::lookup(&self.dictionary, index)?;
                let value = self.decoder.decodeTypedValue()?;
                let flag = match key.flag {
                    Some(flag) => flag,
                    None => {
                        VariantContextUtils::getMetaDataForField(&header, &key.name)?.getType()
                            == VCFHeaderLineType::Flag
                    }
                };
                let value = if flag { Value::Boolean(true) } else { value };
                attributes.put_shared(&key.name, value);
            }
            attributes
        };
        builder.decoded_attributes(attributes, Some(n_info));
        if n_fields < 0 || !alleles.first().is_some_and(Allele::isReference) {
            return Err(self.error(format!("Sites info is malformed: nFormatFields = {n_fields}, nSamples = {samples}, alleles = {}",Value::Alleles(alleles))));
        }
        let alleles: Arc<[Allele]> = alleles.into();
        builder.shared_alleles(Some(alleles.clone()));
        self.decoder.readNextBlock(genotype_size, input)?;
        if samples > 0 {
            let parser = BCF2LazyGenotypesDecoder::new(
                self.samples.clone(),
                self.dictionary.clone(),
                alleles,
                samples,
                n_fields,
            );
            let raw = BCF2LazyData::new(header.clone(), n_fields, self.decoder.take_bytes());
            let ready = if ahead.is_some_and(|needed| needed.calls) && parser.bounded(&raw) {
                parser.shared(&raw).ok()
            } else {
                None
            };
            // Preserve public lazy state, even for a prepared success. A failure
            // is decoded afresh when requested and remains retryable.
            let lazy = if let Some(data) = ready {
                let ready = Cell::new(Some(data));
                LazyGenotypesContext::new(
                    move |_: &BCF2LazyData| Ok(ready.take().expect("first successful decode")),
                    raw,
                    samples,
                )
            } else {
                let calls = self.calls.clone();
                LazyGenotypesContext::new(
                    move |data: &BCF2LazyData| {
                        calls.fetch_add(1, Ordering::Relaxed);
                        parser.shared(data)
                    },
                    raw,
                    samples,
                )
            };
            if !header.samplesWereAlreadySorted() {
                lazy.decode().map_err(VariantContextError::from)?;
            }
            let mut context = lazy.intoContext();
            if ahead.is_some() {
                context.keep_batch_input();
            }
            builder.genotypesNoValidation(context);
        }
        builder.fullyDecoded(true);
        Ok(if ahead.is_some() {
            builder.make_ahead()?
        } else {
            builder.makeOwned()?
        })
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
// Equivalence: EQH-BCF-READ
/// What the caller needed of most records so far, so that a job decodes it. If the caller did it,
/// a thread of the pool would free the results. That takes the lock of the caller's memory all
/// the time, which costs more than the jobs save.
#[derive(Clone, Copy)]
struct Needed {
    info: bool,
    calls: bool,
}
/// The bytes of an INFO or genotype block that a job may expand to values
pub(super) const SHORT: usize = 1024;

// Equivalence: EQH-BCF-READ
/// A window inside the positional stream's current buffer. Only accepting a
/// successful result moves the source. No speculative refill, even on error.
struct Ahead {
    jobs: Batches<Vec<(usize, Option<VariantContext>)>>,
    records: std::vec::IntoIter<(usize, Option<VariantContext>)>,
    pending: usize,
    /// Records that the caller decodes before anything goes to the pool.
    direct: usize,
    needed: Needed,
}

impl Ahead {
    const RECORDS: usize = 64;
    const BYTES: usize = 32768;

    fn lengths(frame: &[u8]) -> Option<(usize, usize)> {
        let sites = u32::from_le_bytes(frame.get(..4)?.try_into().ok()?) as usize;
        let calls = u32::from_le_bytes(frame.get(4..8)?.try_into().ok()?) as usize;
        let total = sites.checked_add(calls)?.checked_add(8)?;
        (total <= 8192 && total <= frame.len()).then_some((sites, total))
    }

    /// No expanding an arbitrary array length or dictionary string in a
    /// worker. INFO is checked separately before the eager fallback.
    fn bounded(site: &[u8]) -> Option<()> {
        let mut rest = site.get(24..)?;
        let alleles = u16::from_le_bytes([site[18], site[19]]);
        let info = u16::from_le_bytes([site[16], site[17]]);
        if !(1..=8).contains(&alleles) || info > 32 {
            return None;
        }
        for _ in 0..=alleles {
            let (ty, size) = typed(&mut rest, 1)?;
            if ty != Type::CHAR || size > 256 {
                return None;
            }
        }
        match rest {
            [0x11, 0, ..] | [0x01, ..] => Some(()),
            _ => None,
        }
    }

    fn submit(&mut self, codec: &BCF2Codec, bytes: &[u8]) -> bool {
        let mut lengths = Vec::with_capacity(Self::RECORDS);
        let mut end = 0;
        while lengths.len() < Self::RECORDS && end < Self::BYTES {
            let Some((sites, total)) = Self::lengths(&bytes[end..]) else {
                break;
            };
            lengths.push((sites, total));
            end += total;
        }
        if end == 0 {
            return false;
        }
        self.pending += end;
        let bytes = bytes[..end].to_vec();
        let mut own = BCF2Codec {
            header: codec.header.clone(),
            dictionary: codec.dictionary.clone(),
            contig_names: codec.contig_names.clone(),
            samples: codec.samples.clone(),
            calls: codec.calls.clone(),
            ..BCF2Codec::default()
        };
        let needed = Some(self.needed);
        self.jobs.submit(move || {
            let mut remaining = &bytes[..];
            let mut records = Vec::with_capacity(lengths.len());
            for (sites, total) in lengths {
                let (frame, rest) = remaining.split_at(total);
                remaining = rest;
                let record = Self::bounded(&frame[8..8 + sites])
                    .and_then(|()| own.decode_blocks(&mut &frame[..], needed).ok());
                records.push((total, record));
            }
            let kept: Vec<_> = records
                .iter()
                .filter_map(|(_, r)| r.as_ref().map(VariantContext::keep))
                .collect();
            (records, Box::new(kept))
        });
        true
    }

    fn next<R: Read>(
        &mut self,
        codec: &mut BCF2Codec,
        input: &mut PositionalBufferedStream<R>,
    ) -> Option<VariantContext> {
        if self.direct > 0 {
            self.direct -= 1;
            return None;
        }
        if self.records.len() == 0 {
            if self.jobs.skip() {
                self.direct = Self::RECORDS - 1;
                return None;
            }
            let bytes = input.buffered_bytes();
            while !self.jobs.full() && self.submit(codec, &bytes[self.pending..]) {}
            let batch = self.jobs.take()?;
            if 2 * batch.iter().filter(|(_, r)| r.is_some()).count() < batch.len() {
                self.jobs.pause();
            }
            self.records = batch.into_iter();
        }
        let (size, record) = self.records.next()?;
        self.pending -= size;
        // On uncertainty the ordinary decoder consumes this very frame.
        let mut record = record?;
        input
            .skip(size as i64)
            .expect("frame is in the current buffer");
        codec.record_no = codec.record_no.wrapping_add(1);
        codec.pos = record.getStart();
        record.accept_record();
        Some(record)
    }
}

impl FeatureCodec for BCF2Codec {
    fn canDecodeAhead(&self) -> bool {
        self.header
            .as_ref()
            .is_some_and(|h| h.samplesWereAlreadySorted() && h.getNGenotypeSamples() <= 8)
    }
    fn bufferedScan<R: Read>(&self) -> Option<BufferedScan<Self, R>> {
        if crate::htsjdk::samtools::util::parallelism::in_job() {
            return None;
        }
        let mut scan = Ahead {
            jobs: Batches::new(),
            records: Vec::new().into_iter(),
            pending: 0,
            direct: 0,
            needed: Needed {
                info: self.dictionary.info.swap(0, Ordering::Relaxed) >= FIRST / 2,
                calls: self.calls.swap(0, Ordering::Relaxed) >= FIRST / 2,
            },
        };
        Some(Box::new(move |codec, input| scan.next(codec, input)))
    }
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
/// The error of a record. The reader adds its file to a TribbleException.
fn record_error(e: Error) -> io::Error {
    match TribbleException::of_class(e.className(), e.getMessage()) {
        Some(e) => io::Error::other(e),
        None => io::Error::other(e),
    }
}
impl BinaryFeatureCodec for BCF2Codec {
    fn decodeBinary<R: Read>(
        &mut self,
        source: &mut PositionalBufferedStream<R>,
    ) -> io::Result<Option<Self::Record>> {
        self.decode(source).map(Some).map_err(record_error)
    }
    fn readBinaryHeader<R: Read>(
        &mut self,
        source: &mut PositionalBufferedStream<R>,
    ) -> io::Result<FeatureCodecHeader<Self::Header>> {
        self.readHeader(source).map_err(io::Error::other)
    }
}

// The binary copy path retains the Tribble iterator's own one-record
// lookahead. It can decline an entire header or a single site without
// seeking or changing the codec's position or error counters.
pub(crate) mod transfer {
    use super::{record_error, BCF2Codec as Decoder, Error};
    use crate::htsjdk::{
        samtools::util::Locatable,
        tribble::{
            readers::PositionalBufferedStream, BinaryFeatureCodec, Feature, FeatureCodec,
            FeatureCodecHeader,
        },
        variant::variantcontext::VariantContext,
    };
    use crate::htsjdk::{
        samtools::util::TupleElement,
        variant::{
            bcf2::BCF2Utils,
            vcf::{VCFHeader, VCFHeaderLineCount as Count, VCFHeaderLineType as Kind},
        },
    };
    use std::{
        cell::{OnceCell, RefCell},
        io::{self, Read},
        rc::Rc,
        sync::Arc,
    };
    #[derive(Clone, Copy)]
    struct Key {
        kind: Kind,
        count: Option<usize>,
        hash: u32,
    }
    // Equivalence: EQH-VCF-COPY
    pub(crate) struct Plan {
        text: Option<Box<text::Projection>>,
        info: Vec<Option<Key>>,
        filters: Vec<bool>,
        samples: usize,
        contigs: Vec<Arc<str>>,
    }
    fn key(name: &str, source: &VCFHeader, output: &VCFHeader) -> Option<Key> {
        if name == "END" || name.is_empty() {
            return None;
        }
        let line = output.getInfoHeaderLine(name)?;
        let kind = line.getType();
        let read = source
            .getFormatHeaderLine(name)
            .map(|l| l.getType())
            .or_else(|| source.getInfoHeaderLine(name).map(|l| l.getType()))?;
        if (read == Kind::Flag) != (kind == Kind::Flag) {
            return None;
        }
        let count = match kind {
            Kind::String => None,
            Kind::Flag => Some(1),
            Kind::Integer | Kind::Float => match line.getCountType() {
                Count::INTEGER => Some(line.getCount().ok()?.try_into().ok()?),
                Count::A => Some(1),
                Count::R => Some(2),
                Count::UNBOUNDED => None,
                _ => return None,
            },
            _ => return None,
        };
        // Fold the hash to p as in java-behavior/docs/hash_map.md.
        let h = name.javaHashCode() as u32;
        Some(Key {
            kind,
            count,
            hash: h ^ (h >> 16),
        })
    }
    fn short_string<'a>(site: &'a [u8], cur: &mut usize) -> Option<&'a [u8]> {
        let code = *site.get(*cur)?;
        if code & 15 != 7 || !(1..15).contains(&(code >> 4)) {
            return None;
        }
        let begin = *cur + 1;
        let end = begin + usize::from(code >> 4);
        let value = site.get(begin..end)?;
        if value[0] == b',' || !value.iter().all(u8::is_ascii_graphic) {
            return None;
        }
        *cur = end;
        Some(value)
    }
    fn word(site: &[u8], off: usize) -> Option<i32> {
        Some(i32::from_le_bytes(site.get(off..off + 4)?.try_into().ok()?))
    }
    impl Plan {
        pub(crate) fn for_text(source: &VCFHeader, out: &VCFHeader) -> Option<Self> {
            let mut plan = Self::new(source, out)?;
            plan.text = Some(Box::new(text::Projection::new(source, out)?));
            Some(plan)
        }
        pub(crate) fn new(source: &VCFHeader, out: &VCFHeader) -> Option<Self> {
            if !source.samplesWereAlreadySorted()
                || !source.hasGenotypingData()
                || source.getNGenotypeSamples() > 0x000f_ffff
                || source.getMetaDataInSortedOrder().ok()? != out.getMetaDataInSortedOrder().ok()?
            {
                return None;
            }
            let dict = BCF2Utils::makeDictionary(source);
            let contigs = source.getContigLines();
            if dict.len() > 128
                || dict != BCF2Utils::makeDictionary(out)
                || !BCF2Utils::headerLinesAreOrderedConsistently(out, source)
                || source.getGenotypeSamples() != out.getGenotypeSamples()
                || contigs.is_empty()
                || contigs
                    .iter()
                    .map(|c| c.getID())
                    .ne(out.getContigLines().iter().map(|c| c.getID()))
            {
                return None;
            }
            let mut names = std::collections::HashSet::new();
            if contigs
                .iter()
                .any(|c| c.getID().is_empty() || !names.insert(c.getID()))
            {
                return None;
            }
            let info = dict.iter().map(|name| key(name, source, out)).collect();
            let filters = dict
                .iter()
                .map(|name| {
                    (name == "PASS" || out.getFilterHeaderLine(name).is_some())
                        && !name.is_empty()
                        && name.bytes().all(|b| b.is_ascii_graphic() && b != b';')
                })
                .collect();
            Some(Self {
                text: None,
                info,
                filters,
                samples: source.getGenotypeSamples().len(),
                contigs: contigs
                    .iter()
                    .map(|c| Arc::<str>::from(c.getID()))
                    .collect(),
            })
        }
        fn canonical_value(data: &[u8], key: Key) -> Option<usize> {
            let descriptor = *data.first()?;
            let ty = descriptor & 15;
            let size = usize::from(descriptor >> 4);
            if !(1..15).contains(&size) || key.count.is_some_and(|n| size != n) {
                return None;
            }
            match key.kind {
                Kind::Integer => {
                    let width = match ty {
                        1 => 1,
                        2 => 2,
                        3 => 4,
                        _ => return None,
                    };
                    let end = 1 + width * size;
                    let items = data.get(1..end)?;
                    let mut needed = 1;
                    for part in items.chunks_exact(width) {
                        let number = match part {
                            [b] => i32::from(*b as i8),
                            [a, b] => i32::from(i16::from_le_bytes([*a, *b])),
                            [a, b, c, d] => i32::from_le_bytes([*a, *b, *c, *d]),
                            _ => return None,
                        };
                        if number == [0, i8::MIN as i32, i16::MIN as i32, i32::MIN][ty as usize] {
                            return None;
                        }
                        needed = needed.max(if (-127..=127).contains(&number) {
                            1
                        } else if (-32767..=32767).contains(&number) {
                            2
                        } else {
                            3
                        });
                    }
                    (needed == ty).then_some(end)
                }
                Kind::Float if ty == 5 && size == 1 => f32::from_bits(word(data, 1)? as u32)
                    .is_finite()
                    .then_some(5),
                Kind::Flag if data.starts_with(&[0x11, 1]) => Some(2),
                Kind::String => {
                    let mut off = 0;
                    short_string(data, &mut off)?;
                    Some(off)
                }
                _ => None,
            }
        }
        // Check the entire site before consuming any fields. Declines go
        // through the original decoder with its cursor still at offset zero.
        fn reorder(&self, site: &[u8]) -> Option<(Arc<str>, i32, i32, Vec<u8>)> {
            if !(24..=65535).contains(&site.len()) {
                return None;
            }
            let contig = word(site, 0)? as usize;
            let pos = word(site, 4)?;
            let len = word(site, 8)?;
            if contig >= self.contigs.len() || pos < 0 || len <= 0 || pos.checked_add(len).is_none()
            {
                return None;
            }
            let qual = word(site, 12)? as u32;
            if qual != 0x7f800001 {
                let q = f32::from_bits(qual);
                let encoded = ((f64::from(q) / -10.0) * -10.0 + 0.0) as f32;
                if !q.is_finite() || q < 0.0 || encoded.to_bits() != qual {
                    return None;
                }
            }
            let flags = word(site, 16)? as u32;
            let n = (flags & 65535) as usize;
            let fields = word(site, 20)? as u32;
            if flags >> 16 != 2
                || !(1..48).contains(&n)
                || fields as i32 <= 0
                || fields >> 24 == 0
                || (fields & 0xffffff) as usize != self.samples
            {
                return None;
            }
            let mut cursor = 24;
            let id = short_string(site, &mut cursor)?;
            if id.contains(&b',') {
                return None;
            }
            let reference = short_string(site, &mut cursor)?;
            let alternate = short_string(site, &mut cursor)?;
            if reference.len() != len as usize
                || reference == alternate
                || !reference
                    .iter()
                    .chain(alternate)
                    .all(|b| matches!(b, b'A' | b'C' | b'G' | b'T' | b'N'))
            {
                return None;
            }
            if *site.get(cursor)? != 0x11
                || !*self.filters.get(usize::from(*site.get(cursor + 1)?))?
            {
                return None;
            }
            cursor += 2;
            let prefix = cursor;
            let mut seen = 0u128;
            let mut order = [(0u16, 0u16); 48];
            let mut members = [0u64; 64];
            let mut occupied = 0u64;
            // hash_map.md B2/B3 give the input and copy sizes, A1 the
            // increasing order of buckets of p. Stay below C1 on input.
            // The second power-of-two table is at least as large as
            // the first. Keys with equal final buckets already tied in
            // the source table. Preserve their original wire order.
            // Decline crowded input buckets before any tree conversion.
            let mut counts = [0u8; 64];
            let initial = n.next_power_of_two() - 1;
            let target = (n * 4 / 3 + 1).next_power_of_two() - 1;
            for (i, slot) in order[..n].iter_mut().enumerate() {
                let begin = cursor;
                if *site.get(cursor)? != 0x11 {
                    return None;
                }
                let index = usize::from(*site.get(cursor + 1)?);
                let key = (*self.info.get(index)?)?;
                let bit = 1u128 << index;
                if seen & bit != 0 {
                    return None;
                }
                seen |= bit;
                cursor += 2;
                cursor += Self::canonical_value(&site[cursor..], key)?;
                let hash = key.hash as usize;
                counts[hash & initial] += 1;
                if counts[hash & initial] > 7 {
                    return None;
                }
                if self.text.is_some() {
                    continue;
                }
                let bucket = hash & target;
                occupied |= 1 << bucket;
                members[bucket] |= 1 << i;
                *slot = (begin as u16, cursor as u16);
            }
            if cursor != site.len() {
                return None;
            }
            if self.text.is_some() {
                // The VCF writer needs text key order, not binary hash buckets.
                return Some((self.contigs[contig].clone(), pos + 1, pos + len, Vec::new()));
            }
            let mut output = Vec::with_capacity(site.len());
            output.extend_from_slice(&site[..prefix]);
            while occupied != 0 {
                let mut field = members[occupied.trailing_zeros() as usize];
                occupied &= occupied - 1;
                while field != 0 {
                    let (s, e) = order[field.trailing_zeros() as usize];
                    output.extend_from_slice(&site[s as usize..e as usize]);
                    field &= field - 1;
                }
            }
            Some((self.contigs[contig].clone(), pos + 1, pos + len, output))
        }
    }

    // Private projection of canonical typed positions into the VCF writer.
    // All ineligible sites, sample layouts and integer sentinels defer to
    // the full codec before the caller can observe an output or error.
    pub(crate) mod text {
        use super::{super::number, short_string, word, BCF2Utils, Kind, VCFHeader};
        use crate::htsjdk::{
            samtools::util::{java17_decimal::formatFixed, JavaComparable},
            variant::vcf::{VCFConstants, VCFEncoder},
        };
        const MAX_GENOTYPE_QUAL: u32 = VCFConstants::MAX_GENOTYPE_QUAL as u32;
        struct Field {
            name: String,
            /// An array of any length, with missing values at its end. Otherwise it is one value.
            list: bool,
            /// The place among all names in the FORMAT column.
            rank: usize,
        }
        // Equivalence: EQH-BCF-CALLS
        /// Writes the FORMAT and sample columns from the bytes of a genotype block.
        pub(crate) struct Columns {
            fields: Vec<Option<Field>>,
            samples: usize,
        }
        impl Columns {
            /// `out` belongs to the encoder. It has to declare a key, but its type has no effect.
            pub(crate) fn new(source: &VCFHeader, out: &VCFHeader) -> Option<Self> {
                let samples = source.getGenotypeSamples();
                if !source.samplesWereAlreadySorted()
                    || samples.is_empty()
                    || samples != out.getGenotypeSamples()
                    || samples
                        .windows(2)
                        .any(|names| names[0].javaCompareTo(&names[1]) >= 0)
                {
                    return None;
                }
                // Restrict to ASCII so this order also matches Java string order.
                let ascii = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_');
                let mut fields: Vec<_> = BCF2Utils::makeDictionary(source)
                    .into_iter()
                    .map(|name| {
                        if name.is_empty()
                            || !name.bytes().all(ascii)
                            || matches!(name.as_str(), "FT" | "GL")
                            || !out.hasFormatLine(&name)
                        {
                            return None;
                        }
                        let list = matches!(name.as_str(), "AD" | "PL");
                        Some(Field {
                            name,
                            list,
                            rank: 0,
                        })
                    })
                    .collect();
                let mut order: Vec<_> = fields.iter_mut().flatten().collect();
                order.sort_unstable_by(|a, b| {
                    (a.name != "GT", &a.name).cmp(&(b.name != "GT", &b.name))
                });
                if order.first()?.name != "GT" {
                    return None;
                }
                for (rank, key) in order.into_iter().enumerate() {
                    key.rank = rank;
                }
                Some(Self {
                    fields,
                    samples: samples.len(),
                })
            }
            /// `alleles` counts those of the record. None leaves a part of the text in `result`:
            /// the block then needs the ordinary decoder.
            pub(crate) fn append(
                &self,
                mut data: &[u8],
                fields: usize,
                alleles: usize,
                result: &mut String,
            ) -> Option<()> {
                let mut columns = Vec::with_capacity(fields.min(16));
                for _ in 0..fields {
                    let key = self.fields.get(number(&mut data)?)?.as_ref()?;
                    let descriptor = *data.first()?;
                    let (count, width) = match (usize::from(descriptor >> 4), descriptor & 15) {
                        (count @ 1..15, 1) => (count, 1),
                        (count @ 1..15, 2) => (count, 2),
                        (count @ 1..15, 3) => (count, 4),
                        _ => return None,
                    };
                    if !key.list && count != if key.rank == 0 { 2 } else { 1 } {
                        return None;
                    }
                    let stride = count * width;
                    let raw = data[1..].get(..self.samples * stride)?;
                    data = &data[1 + raw.len()..];
                    columns.push((key, width, stride, raw));
                }
                columns.sort_unstable_by_key(|(key, ..)| key.rank);
                if !data.is_empty() || columns.windows(2).any(|two| two[0].0.rank == two[1].0.rank)
                {
                    return None;
                }
                // The key of a field without any value is left out.
                columns.retain(|&(_, width, stride, raw)| {
                    raw.chunks_exact(stride)
                        .any(|values| !is_missing(&values[..width]))
                });
                let (&(Field { rank: 0, .. }, 1, _, calls), columns) = columns.split_first()?
                else {
                    return None;
                };
                result.push_str("\tGT");
                for (key, ..) in columns {
                    result.push(':');
                    result.push_str(&key.name);
                }
                let allele = |out: &mut String, code: u8| {
                    let index = usize::from(code >> 1);
                    if code > 127 || index > alleles {
                        return None;
                    }
                    match index.checked_sub(1) {
                        Some(index) => unsigned(out, index as u32),
                        None => out.push('.'),
                    }
                    Some(())
                };
                for (sample, call) in calls.as_chunks::<2>().0.iter().enumerate() {
                    result.push('\t');
                    allele(result, call[0])?;
                    result.push(if call[1] & 1 == 0 { '/' } else { '|' });
                    allele(result, call[1])?;
                    // Missing values at the end are left out.
                    let mut kept = result.len();
                    for &(key, width, stride, raw) in columns {
                        let values = &raw[sample * stride..][..stride];
                        let mut separator = ':';
                        for value in values.chunks_exact(width) {
                            if is_missing(value) {
                                break;
                            }
                            // VCF output caps GQ. Let the normal formatter apply that rule.
                            let value = u32::try_from(integer(value)?).ok()?;
                            if value > MAX_GENOTYPE_QUAL && key.name == "GQ" {
                                return None;
                            }
                            result.push(separator);
                            unsigned(result, value);
                            separator = ',';
                        }
                        if separator == ':' {
                            result.push_str(":.");
                        } else {
                            kept = result.len();
                        }
                    }
                    result.truncate(kept);
                }
                Some(())
            }
        }
        fn integer(value: &[u8]) -> Option<i32> {
            Some(match value {
                [a] => i32::from(*a as i8),
                [a, b] => i32::from(i16::from_le_bytes([*a, *b])),
                [a, b, c, d] => i32::from_le_bytes([*a, *b, *c, *d]),
                _ => return None,
            })
        }
        /// The smallest number of its type
        fn is_missing(value: &[u8]) -> bool {
            matches!(value, [0x80] | [0, 0x80] | [0, 0, 0, 0x80])
        }

        fn unsigned(out: &mut String, mut value: u32) {
            // Numeric genotype fields are commonly shorter than a machine
            // word. Append validated decimal pairs without constructing and
            // validating a temporary UTF-8 buffer for each small integer.
            const PAIRS: [&str; 100] = [
                "00", "01", "02", "03", "04", "05", "06", "07", "08", "09", "10", "11", "12", "13",
                "14", "15", "16", "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27",
                "28", "29", "30", "31", "32", "33", "34", "35", "36", "37", "38", "39", "40", "41",
                "42", "43", "44", "45", "46", "47", "48", "49", "50", "51", "52", "53", "54", "55",
                "56", "57", "58", "59", "60", "61", "62", "63", "64", "65", "66", "67", "68", "69",
                "70", "71", "72", "73", "74", "75", "76", "77", "78", "79", "80", "81", "82", "83",
                "84", "85", "86", "87", "88", "89", "90", "91", "92", "93", "94", "95", "96", "97",
                "98", "99",
            ];
            if value < 10_000 {
                if value < 10 {
                    out.push(char::from(b'0' + value as u8));
                    return;
                }
                if value >= 100 {
                    let high = value / 100;
                    if high < 10 {
                        out.push(char::from(b'0' + high as u8));
                    } else {
                        out.push_str(PAIRS[high as usize]);
                    }
                }
                out.push_str(PAIRS[(value % 100) as usize]);
                return;
            }
            let mut b = [0u8; 10];
            let mut pos = b.len();
            while value >= 100 {
                pos -= 2;
                let rest = value % 100;
                b[pos] = b'0' + (rest / 10) as u8;
                b[pos + 1] = b'0' + (rest % 10) as u8;
                value /= 100;
            }
            if value >= 10 {
                pos -= 1;
                b[pos] = b'0' + (value % 10) as u8;
                value /= 10;
            }
            pos -= 1;
            b[pos] = b'0' + value as u8;
            out.push_str(std::str::from_utf8(&b[pos..]).expect("decimal digits"));
        }
        fn signed(out: &mut String, value: i32) {
            if value < 0 {
                out.push('-');
            }
            unsigned(out, value.unsigned_abs());
        }
        fn quality(out: &mut String, phred: f64) {
            // At one and above, the standard INFO formatter uses the
            // same two decimal places as QUAL, including its tie path.
            if phred >= 1.0 {
                VCFEncoder::appendVCFDouble(out, phred);
            } else {
                out.push_str(&formatFixed(phred, 2));
            }
            if out.ends_with(".00") {
                out.truncate(out.len() - 3);
            }
        }
        struct TextKey {
            name: String,
            kind: Kind,
            order: usize,
        }
        pub(super) struct Projection {
            keys: Vec<Option<TextKey>>,
            filters: Vec<Option<String>>,
            samples: Columns,
        }
        impl Projection {
            pub(super) fn new(source: &VCFHeader, out: &VCFHeader) -> Option<Self> {
                let samples = Columns::new(source, out)?;
                let dictionary = BCF2Utils::makeDictionary(source);
                let mut keys: Vec<_> = dictionary
                    .iter()
                    .map(|key| {
                        if key.is_empty()
                            || !key
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_'))
                        {
                            return None;
                        }
                        let line = out.getInfoHeaderLine(key)?;
                        let kind = line.getType();
                        if (kind == Kind::Flag)
                            != (line.isFixedCount() && line.getCount().ok()? == 0)
                        {
                            return None;
                        }
                        Some(TextKey {
                            name: key.clone(),
                            kind,
                            order: 0,
                        })
                    })
                    .collect();
                let mut sorted: Vec<_> = keys.iter_mut().flatten().collect();
                sorted.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                for (i, key) in sorted.into_iter().enumerate() {
                    key.order = i;
                }
                let filters = dictionary
                    .iter()
                    .map(|name| {
                        if name == "PASS"
                            || (name != "."
                                && out.getFilterHeaderLine(name).is_some()
                                && !name.is_empty()
                                && name.bytes().all(|b| b.is_ascii_graphic() && b != b';'))
                        {
                            Some(name.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                Some(Self {
                    keys,
                    samples,
                    filters,
                })
            }
            // Only use a canonical site already checked by the matching binary plan.
            pub(super) fn render(
                &self,
                name: &str,
                pos: i32,
                site: &[u8],
                calls: &[u8],
                dst: &mut String,
            ) -> Option<()> {
                let mut off = 24;
                let id = std::str::from_utf8(short_string(site, &mut off)?).ok()?;
                let reference = std::str::from_utf8(short_string(site, &mut off)?).ok()?;
                let alternate = std::str::from_utf8(short_string(site, &mut off)?).ok()?;
                if *site.get(off)? != 0x11 {
                    return None;
                }
                let filter = self
                    .filters
                    .get(usize::from(*site.get(off + 1)?))?
                    .as_ref()?;
                off += 2;
                dst.push_str(name);
                dst.push('\t');
                signed(dst, pos);
                for cell in [id, reference, alternate] {
                    dst.push('\t');
                    dst.push_str(cell);
                }
                dst.push('\t');
                let q = word(site, 12)? as u32;
                if q == 0x7f800001 {
                    dst.push('.');
                } else {
                    let phred = f64::from(f32::from_bits(q)) / -10.0 * -10.0 + 0.0;
                    quality(dst, phred);
                }
                dst.push('\t');
                dst.push_str(filter);
                dst.push('\t');
                let mut location = [0u16; 128];
                let mut set = 0u128;
                while off < site.len() {
                    let id = usize::from(*site.get(off + 1)?);
                    let key = self.keys.get(id)?.as_ref()?;
                    let code = *site.get(off + 2)?;
                    let count = usize::from(code >> 4);
                    let size = match (key.kind, code & 15) {
                        (Kind::String, 7) => count,
                        (Kind::Flag | Kind::Integer, 1) => count,
                        (Kind::Integer, 2) => 2 * count,
                        (Kind::Integer, 3) | (Kind::Float, 5) => 4 * count,
                        _ => return None,
                    };
                    location[key.order] = off.try_into().ok()?;
                    set |= 1 << key.order;
                    off += 3 + size;
                }
                if off != site.len() || set == 0 {
                    return None;
                }
                while set != 0 {
                    let start = usize::from(location[set.trailing_zeros() as usize]);
                    set &= set - 1;
                    let key = self.keys.get(usize::from(site[start + 1]))?.as_ref()?;
                    let code = site[start + 2];
                    let b = &site[start + 3..];
                    dst.push_str(&key.name);
                    if key.kind != Kind::Flag {
                        dst.push('=');
                        let count = usize::from(code >> 4);
                        if key.kind == Kind::String {
                            dst.push_str(std::str::from_utf8(b.get(..count)?).ok()?);
                        } else {
                            for i in 0..count {
                                if i > 0 {
                                    dst.push(',');
                                }
                                match code & 15 {
                                    1 => signed(dst, i32::from(b[i] as i8)),
                                    2 => signed(
                                        dst,
                                        i32::from(i16::from_le_bytes([b[i * 2], b[i * 2 + 1]])),
                                    ),
                                    3 => signed(dst, word(b, 4 * i)?),
                                    5 => VCFEncoder::appendVCFDouble(
                                        dst,
                                        f64::from(f32::from_bits(word(b, i * 4)? as u32)),
                                    ),
                                    _ => return None,
                                }
                            }
                        }
                    }
                    if set != 0 {
                        dst.push(';');
                    }
                }
                self.samples.append(calls, usize::from(site[23]), 2, dst)
            }
        }
    }
    // Keep the codec name for AbstractFeatureReader's binary/Tabix error.
    #[derive(Default)]
    pub(crate) struct BCF2Codec {
        decoder: Rc<RefCell<Decoder>>,
        pub(crate) plan: Rc<OnceCell<Plan>>,
    }
    enum Diagnostic {
        Binary(Vec<u8>, Rc<RefCell<Decoder>>),
        Text(String, Rc<RefCell<crate::htsjdk::variant::vcf::VCFCodec>>),
    }
    pub(crate) struct Encoded {
        contig: Arc<str>,
        start: i32,
        end: i32,
        pub(crate) site: Vec<u8>,
        pub(crate) calls: Vec<u8>,
        pub(crate) rendered: Option<String>,
        original: Diagnostic,
    }
    impl Encoded {
        pub(crate) fn text(
            contig: Arc<str>,
            start: i32,
            end: i32,
            site: Vec<u8>,
            calls: Vec<u8>,
            line: String,
            codec: Rc<RefCell<crate::htsjdk::variant::vcf::VCFCodec>>,
        ) -> Self {
            Self {
                contig,
                start,
                end,
                site,
                calls,
                rendered: None,
                original: Diagnostic::Text(line, codec),
            }
        }
        // On write failure the transfer stops. Recreate the diagnostic
        // from the source bytes without another read from the input.
        pub(crate) fn describe(&self) -> String {
            let vc = match &self.original {
                Diagnostic::Binary(site, decoder) => {
                    let mut codec = decoder.borrow_mut();
                    codec.decoder.setRecordBytes(site.as_slice());
                    let mut input = PositionalBufferedStream::new(self.calls.as_slice());
                    let length = self.calls.len() as i32;
                    codec.decode_site(&mut input, length, None).ok()
                }
                Diagnostic::Text(line, decoder) => {
                    let mut codec = decoder.borrow_mut();
                    codec
                        .decode(line)
                        .ok()
                        .flatten()
                        .and_then(|v| v.fullyDecode(codec.getHeader()?, false).ok())
                }
            };
            vc.and_then(|v| v.toString().ok()).unwrap_or_default()
        }
    }
    pub(crate) enum Record {
        Encoded(Encoded),
        Parsed(Box<VariantContext>),
    }
    impl Record {
        pub(crate) fn contig_and_start(&self) -> (Arc<str>, i32) {
            match self {
                Self::Encoded(r) => (Arc::clone(&r.contig), r.start),
                Self::Parsed(v) => (v.shared_contig(), v.getStart()),
            }
        }
    }
    impl Locatable for Encoded {
        fn getContig(&self) -> Option<&str> {
            Some(&self.contig)
        }
        fn getStart(&self) -> i32 {
            self.start
        }
        fn getEnd(&self) -> i32 {
            self.end
        }
    }
    impl Feature for Encoded {
        fn description(&self) -> String {
            self.describe()
        }
    }
    impl Locatable for Record {
        fn getContig(&self) -> Option<&str> {
            match self {
                Self::Encoded(r) => r.getContig(),
                Self::Parsed(v) => Some(v.getContig()),
            }
        }
        fn getStart(&self) -> i32 {
            match self {
                Self::Encoded(r) => r.getStart(),
                Self::Parsed(v) => v.getStart(),
            }
        }
        fn getEnd(&self) -> i32 {
            match self {
                Self::Encoded(r) => r.getEnd(),
                Self::Parsed(v) => v.getEnd(),
            }
        }
    }
    impl Feature for Record {
        fn description(&self) -> String {
            match self {
                Self::Encoded(r) => r.description(),
                Self::Parsed(v) => v.description(),
            }
        }
    }
    impl FeatureCodec for BCF2Codec {
        type Record = Record;
        type Header = Arc<VCFHeader>;
        type Source<R: Read> = PositionalBufferedStream<R>;
        type IndexableSource<R: Read> = PositionalBufferedStream<R>;
        fn canDecode(&self, path: &str) -> bool {
            self.decoder.borrow().canDecode(path)
        }
        fn getFeatureType(&self) -> &'static str {
            self.decoder.borrow().getFeatureType()
        }
    }
    impl BCF2Codec {
        fn next<R: Read>(&self, source: &mut PositionalBufferedStream<R>) -> Result<Record, Error> {
            let mut codec = self.decoder.borrow_mut();
            let length = codec.read_site(source)?;
            if let Some(plan) = self.plan.get() {
                if let Some((contig, start, end, site)) =
                    codec.decoder.getRecordBytes().and_then(|s| plan.reorder(s))
                {
                    codec.pos = start;
                    let original = codec.decoder.take_bytes();
                    let calls = usize::try_from(length)
                        .ok()
                        .and_then(|length| source.take_buffered(length));
                    match calls {
                        Some(calls) => codec.decoder.setRecordBytes(calls),
                        None => codec.decoder.readNextBlock(length, source)?,
                    }
                    let calls = codec.decoder.take_bytes();
                    let rendered = if let Some(projection) = &plan.text {
                        let mut row = String::with_capacity(original.len() + calls.len());
                        if projection
                            .render(&contig, start, &original, &calls, &mut row)
                            .is_none()
                        {
                            // Restore the cursor and parse in the current lookahead,
                            // without pulling another byte from the underlying stream.
                            codec.decoder.setRecordBytes(original);
                            let mut input = PositionalBufferedStream::new(calls.as_slice());
                            return codec
                                .decode_site(&mut input, length, None)
                                .map(|vc| Record::Parsed(Box::new(vc)));
                        }
                        Some(row)
                    } else {
                        None
                    };
                    return Ok(Record::Encoded(Encoded {
                        rendered,
                        contig,
                        start,
                        end,
                        site,
                        calls,
                        original: Diagnostic::Binary(original, self.decoder.clone()),
                    }));
                }
            }
            codec
                .decode_site(source, length, None)
                .map(|v| Record::Parsed(Box::new(v)))
        }
    }
    impl BinaryFeatureCodec for BCF2Codec {
        fn decodeBinary<R: Read>(
            &mut self,
            source: &mut PositionalBufferedStream<R>,
        ) -> io::Result<Option<Record>> {
            self.next(source).map(Some).map_err(record_error)
        }
        fn readBinaryHeader<R: Read>(
            &mut self,
            source: &mut PositionalBufferedStream<R>,
        ) -> io::Result<FeatureCodecHeader<Arc<VCFHeader>>> {
            self.decoder.borrow_mut().readBinaryHeader(source)
        }
    }
    // A sorted run may outlive its input reader. Save only the original bytes
    // and ordinal. In particular do not retain a mutable decoder across rows.
    pub(crate) struct SourceRow {
        site: Vec<u8>,
        calls: Vec<u8>,
        ordinal: i32,
    }
    impl SourceRow {
        pub(crate) fn decode(&self, header: &Arc<VCFHeader>) -> io::Result<VariantContext> {
            let mut codec = Decoder {
                version: Some(Decoder::ALLOWED_BCF_VERSION),
                record_no: self.ordinal,
                ..Default::default()
            };
            codec.install_header(header).map_err(record_error)?;
            codec.decoder.setRecordBytes(self.site.clone());
            let mut input = PositionalBufferedStream::new(self.calls.as_slice());
            codec
                .decode_site(&mut input, self.calls.len() as i32, None)
                .map_err(record_error)
        }
    }

    // Preserve the binary codec name in Tribble errors, including the
    // rejection of Tabix indices on a binary stream.
    pub(crate) mod sites {
        use super::{
            io, record_error, Arc, BinaryFeatureCodec, Diagnostic, FeatureCodec,
            FeatureCodecHeader, Plan, PositionalBufferedStream, Read, Record, SourceRow, VCFHeader,
        };
        use crate::htsjdk::variant::vcf::{VCFPlainSite, VCFSiteRecord};

        #[derive(Default)]
        pub(crate) struct BCF2Codec {
            inner: super::BCF2Codec,
            accept: Option<fn(&VCFHeader, &str) -> bool>,
        }
        impl BCF2Codec {
            pub(crate) fn selected(accept: fn(&VCFHeader, &str) -> bool) -> Self {
                Self {
                    accept: Some(accept),
                    ..Default::default()
                }
            }
        }
        impl FeatureCodec for BCF2Codec {
            type Record = VCFSiteRecord;
            type Header = Arc<VCFHeader>;
            type Source<R: Read> = PositionalBufferedStream<R>;
            type IndexableSource<R: Read> = PositionalBufferedStream<R>;
            fn canDecode(&self, path: &str) -> bool {
                self.inner.canDecode(path)
            }
            fn getFeatureType(&self) -> &'static str {
                self.inner.getFeatureType()
            }
        }
        impl BinaryFeatureCodec for BCF2Codec {
            fn readBinaryHeader<R: Read>(
                &mut self,
                source: &mut PositionalBufferedStream<R>,
            ) -> io::Result<FeatureCodecHeader<Arc<VCFHeader>>> {
                let result = self.inner.readBinaryHeader(source)?;
                // A plan is valid for exactly one immutable input header.
                self.inner.plan = Default::default();
                if let Some(header) = result.getHeaderValue() {
                    if let Some(plan) = Plan::for_text(header, header) {
                        let _ = self.inner.plan.set(plan);
                    }
                }
                Ok(result)
            }
            fn decodeBinary<R: Read>(
                &mut self,
                source: &mut PositionalBufferedStream<R>,
            ) -> io::Result<Option<VCFSiteRecord>> {
                let item = match self.inner.next(source).map_err(record_error)? {
                    Record::Parsed(value) => VCFSiteRecord::Parsed(value),
                    Record::Encoded(raw) => {
                        let Diagnostic::Binary(site, decoder) = raw.original else {
                            unreachable!("binary reader returned text");
                        };
                        let mut state = decoder.borrow_mut();
                        let header = state.header.as_ref().expect("header precedes records");
                        if self.accept.is_some_and(|accept| {
                            !accept(header, raw.rendered.as_deref().expect("text projection"))
                        }) {
                            // No seeking, header reconstruction, reordering, or additional
                            // lookahead for a site the downstream consumer cannot use.
                            state.decoder.setRecordBytes(site);
                            let mut input = PositionalBufferedStream::new(raw.calls.as_slice());
                            let typed = state
                                .decode_site(&mut input, raw.calls.len() as i32, None)
                                .map_err(record_error)?;
                            return Ok(Some(VCFSiteRecord::parsed(typed)));
                        }
                        let row = SourceRow {
                            site,
                            calls: raw.calls,
                            ordinal: state.record_no,
                        };
                        VCFSiteRecord::Plain(VCFPlainSite::binary(
                            raw.rendered.expect("only text projections are installed"),
                            raw.contig.len(),
                            raw.start,
                            raw.end,
                            header,
                            row,
                        ))
                    }
                };
                Ok(Some(item))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{htsjdk::tribble::lines_ahead::PAUSE, testing::Random};

    fn header() -> Vec<u8> {
        let text = b"##fileformat=VCFv4.2\n##contig=<ID=one,length=20000>\n\
        ##FILTER=<ID=f,Description=\"filter\">\n\
        ##INFO=<ID=X,Number=.,Type=String,Description=\"values\">\n\
        ##FORMAT=<ID=GT,Number=1,Type=String,Description=\"call\">\n\
        #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ts\n\0";
        let mut bytes = b"BCF\x02\x01".to_vec();
        bytes.extend((text.len() as i32).to_le_bytes());
        bytes.extend(text);
        bytes
    }

    fn append(file: &mut Vec<u8>, pos: i32, info: &[u8], calls: &[u8]) {
        let mut site = Vec::new();
        for n in [0, pos - 1, 1, 0, (2 << 16) | 1, (1 << 24) | 1] {
            site.extend(n.to_le_bytes());
        }
        site.extend(b"\x17.\x17A\x17G\x11\0");
        site.extend(info);
        file.extend((site.len() as i32).to_le_bytes());
        file.extend((calls.len() as i32).to_le_bytes());
        file.extend(site);
        file.extend(calls);
    }

    const GT: &[u8] = &[0x11, 3, 0x21, 2, 4];
    const INFO: &[u8] = b"\x11\x02\x57,a,,b";

    /// One value of a genotype field: small, missing, the end of a vector of BCF 2.2 or any other
    fn genotype_value(random: &mut Random, width: usize) -> Vec<u8> {
        let smallest = [0, 0, 0, 0x80];
        match random.below(12) {
            0..2 => smallest[4 - width..].to_vec(),
            2 if random.one_in(4) => {
                let mut end = smallest[4 - width..].to_vec();
                end[0] |= 1;
                end
            }
            3 => (0..width).map(|_| random.below(256) as u8).collect(),
            _ => (random.below(120) as i32).to_le_bytes()[..width].to_vec(),
        }
    }

    #[test]
    fn genotype_blocks_are_written_like_decoded_genotypes() {
        use crate::htsjdk::variant::vcf::VCFEncoder;

        const FIELDS: [(&str, &str); 9] = [
            ("GT", "Number=1,Type=String"),
            ("DP", "Number=1,Type=Integer"),
            ("GQ", "Number=1,Type=Integer"),
            ("AD", "Number=R,Type=Integer"),
            ("PL", "Number=G,Type=Integer"),
            ("MIN_DP", "Number=1,Type=Integer"),
            ("A.1", "Number=.,Type=Integer"),
            ("FT", "Number=.,Type=String"),
            ("A-1", "Number=1,Type=Integer"),
        ];
        let header = |without: Option<usize>, samples: &str| {
            let mut text = "##fileformat=VCFv4.2\n##contig=<ID=one,length=20000>\n".to_owned();
            for (i, (name, kind)) in FIELDS.iter().enumerate() {
                if Some(i) != without {
                    text += &format!("##FORMAT=<ID={name},{kind},Description=\"x\">\n");
                }
            }
            text += "#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT";
            text += samples;
            let mut bytes = b"BCF\x02\x01".to_vec();
            bytes.extend((text.len() as i32 + 2).to_le_bytes());
            bytes.extend(text.bytes().chain(*b"\n\0"));
            let mut codec = BCF2Codec::new();
            let mut input = PositionalBufferedStream::new(&bytes[..]);
            codec.readHeader(&mut input).unwrap();
            codec
        };
        let sorted = "\ta\tb\tc";
        let mut codecs = [header(None, sorted), header(None, "\tb\ta\tc")];
        let mut encoders = Vec::new();
        for without in (0..FIELDS.len()).map(Some).chain([None; 20]) {
            for samples in [sorted, sorted, sorted, "\ta\tb"] {
                let out = header(without, samples).header.unwrap();
                for allow in [false, true] {
                    encoders.push(VCFEncoder::new(out.clone(), allow, false));
                }
                encoders.push(VCFEncoder::new(out, false, true));
            }
        }
        let mut random = Random::new(1);
        let mut kept = 0;
        for _ in 0..40_000 {
            let (count, i) = random.pick(&[(2, 0), (2, 0), (2, 0), (1, 1), (2, 2), (3, 3)]);
            let known = if random.one_in(4) { FIELDS.len() } else { 7 };
            let mut names: Vec<_> = random.many(4, |random| random.below(known));
            if !random.one_in(20) {
                names.sort_unstable();
                names.dedup();
                names.retain(|&i| i != 0);
                names.insert(random.below(names.len() + 1), 0);
            }
            let codec = &mut codecs[usize::from(random.one_in(10))];
            let mut calls = Vec::new();
            for &i in &names {
                let (name, _) = FIELDS[i];
                let number = codec.dictionary.iter().position(|f| *f.name == *name);
                calls.extend([0x11, number.unwrap() as u8]);
                let size = match name {
                    _ if random.one_in(30) => random.below(15),
                    "GT" => 2,
                    "AD" | "PL" => 1 + random.below(4),
                    _ => 1,
                };
                let ty = match name {
                    "FT" => 7,
                    "GT" if !random.one_in(30) => 1,
                    _ => 1 + random.below(3),
                };
                calls.push((size << 4 | ty) as u8);
                let absent = i != 0 && random.one_in(8);
                for _ in 0..3 * size {
                    if name == "GT" && ty == 1 && !random.one_in(40) {
                        calls.push(random.below(2 * count as usize + 2) as u8);
                    } else if ty == 7 {
                        calls.push(b'a' + random.below(3) as u8);
                    } else if absent {
                        calls.extend(&[0, 0, 0, 0x80][4 - (1 << (ty - 1))..]);
                    } else {
                        calls.extend(genotype_value(&mut random, 1 << (ty - 1)));
                    }
                }
            }
            if random.one_in(50) {
                calls.pop();
            }
            let alleles = [
                &b"\x17A\x17G"[..],
                b"\x17A",
                b"\x17A\x17.",
                b"\x17A\x17G\x27GT",
            ];
            let mut site = Vec::new();
            for n in [0, 8, 1, 0, count << 16, (names.len() as i32) << 24 | 3] {
                site.extend(i32::to_le_bytes(n));
            }
            site.extend([&b"\x17."[..], alleles[i], b"\x11\0"].concat());
            let mut record = || {
                codec.decoder.setRecordBytes(site.as_slice());
                codec.decode_site(&mut &calls[..], calls.len() as i32, None)
            };
            let (Ok(lazy), Ok(decoded)) = (record(), record()) else {
                continue;
            };
            let _ = decoded.getGenotypes().decode();
            let encoder = &encoders[random.below(encoders.len())];
            let expected = encoder.encode(&decoded);
            assert_eq!(encoder.encode(&lazy), expected, "{names:?} {calls:x?}");
            kept += usize::from(lazy.getGenotypes().isLazyWithData() && expected.is_ok());
        }
        assert!(kept > 5_000, "{kept}");
    }

    #[test]
    fn unused_info_is_checked_before_the_next_block() {
        let mut bytes = header();
        append(&mut bytes, 1, &[0x11, 1, 0x11, 8], GT);
        let mut codec = BCF2Codec::new();
        let mut input = PositionalBufferedStream::new(&bytes[..]);
        codec.readHeader(&mut input).unwrap();
        let Err(err) = codec.decode(&mut input) else {
            panic!("accepted INFO without metadata");
        };
        assert_eq!(err.className(), "htsjdk.tribble.TribbleException");
        assert_eq!(err.getMessage(), Some("Fully decoding VariantContext requires header line for all fields, but none was found for f"));
        assert_eq!(input.getPosition() as usize, bytes.len() - GT.len());
    }

    #[test]
    fn info_type_precedes_missing_metadata_and_truncated_genotypes() {
        let mut bytes = header();
        for i in 1..=230 {
            append(&mut bytes, i, INFO, GT);
        }
        append(&mut bytes, 231, &[0x11, 1, 0x1f], GT);
        bytes.pop();
        for parallel in [false, true] {
            let mut codec = BCF2Codec::new();
            let mut input = PositionalBufferedStream::new(&bytes[..]);
            codec.readHeader(&mut input).unwrap();
            let mut next = codec.bufferedScan().unwrap();
            for pos in 1..=231 {
                let result = if parallel {
                    next(&mut codec, &mut input)
                        .map(Ok)
                        .unwrap_or_else(|| codec.decode(&mut input))
                } else {
                    codec.decode(&mut input)
                };
                if pos <= 230 {
                    assert_eq!(result.unwrap().getStart(), pos);
                } else {
                    let error = result.unwrap_err();
                    assert_eq!(
                        error.className(),
                        "java.lang.ArrayIndexOutOfBoundsException"
                    );
                    assert_eq!(
                        error.getMessage(),
                        Some("Index 15 out of bounds for length 8")
                    );
                    assert_eq!(codec.record_no, 231);
                    assert_eq!(codec.pos, 231);
                }
            }
        }
    }

    /// UpdateVcfSequenceDictionary changes the contigs in the header that the reader holds. Raw
    /// genotypes name their fields by the place of a header line, and a writer sorts the lines.
    #[test]
    fn a_shared_header_passes_genotypes_on_if_its_lines_are_sorted() {
        use crate::htsjdk::samtools::{SAMSequenceDictionary, SAMSequenceRecord};
        use crate::htsjdk::variant::variantcontext::writer::VariantContextWriterBuilder;

        let damaged = [0x11, 127, 0x21, 2, 4];
        let info = b"##INFO=<ID=X,Number=.,Type=String,Description=\"values\">\n";
        for (shared, sorted) in [(false, true), (true, false), (true, true)] {
            let mut bytes = header();
            let mut fields = [2, 3];
            if sorted {
                let at = bytes.windows(info.len()).position(|w| w == info).unwrap();
                bytes.drain(at..at + info.len());
                let end = bytes.windows(6).position(|w| w == b"#CHROM").unwrap();
                bytes.splice(end..end, *info);
                fields = [3, 2];
            }
            let info = [&[0x11, fields[0]], &INFO[2..]].concat();
            let calls = [0x11, fields[1], 0x21, 2, 4];
            append(&mut bytes, 1, &info, &calls);
            append(&mut bytes, 2, &info, &damaged);
            let mut codec = BCF2Codec::new();
            let mut input = PositionalBufferedStream::new(&bytes[..]);
            let read = codec.readHeader(&mut input).unwrap();
            let mut changed = VCFHeader::clone(read.getHeaderValue().unwrap());
            let contigs = ["two", "one"].map(|name| SAMSequenceRecord::new(name, 20000).unwrap());
            let contigs = SAMSequenceDictionary::fromSequences(contigs).unwrap();
            changed.setSequenceDictionary(&contigs).unwrap();
            let name = format!("shared-{}-{shared}-{sorted}.bcf", std::process::id());
            let path = std::env::temp_dir().join(name);
            let mut builder = VariantContextWriterBuilder::new();
            builder.clearOptions().setOutputFile(&path).unwrap();
            if shared {
                builder.shareInputHeader();
            }
            let mut writer = builder.build().unwrap();
            writer.writeHeader(&changed).unwrap();
            writer.add(codec.decode(&mut input).unwrap()).unwrap();
            let passed = shared && sorted;
            let added = writer.add(codec.decode(&mut input).unwrap());
            assert_eq!(added.is_ok(), passed, "{shared} {sorted}");
            writer.close().unwrap();
            let written = std::fs::read(&path).unwrap();
            // The output names GT as its own header does.
            assert!(written.ends_with(if passed {
                &damaged
            } else {
                &[0x11, 2, 0x21, 2, 4]
            }));
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn a_missing_allele_is_a_null_string() {
        let mut bytes = header();
        append(&mut bytes, 1, INFO, GT);
        let reference = bytes.windows(2).rposition(|w| w == b"\x17A").unwrap();
        bytes[reference] = 0x07;
        let mut codec = BCF2Codec::new();
        let mut input = PositionalBufferedStream::new(&bytes[..]);
        codec.readHeader(&mut input).unwrap();
        let error = codec.decode(&mut input).unwrap_err();
        assert_eq!(error.className(), "java.lang.NullPointerException");
        let expected = "Cannot invoke \"String.getBytes()\" because \"bases\" is null";
        assert_eq!(error.getMessage(), Some(expected));
    }

    /// An END with commas in a BCF file is a list from Arrays.asList, one in text an ArrayList.
    #[test]
    fn a_failed_cast_names_the_class_of_the_list() {
        use crate::htsjdk::variant::vcf::{VCFCodec, VCFHeaderVersion};

        let end = "##INFO=<ID=END,Number=.,Type=String,Description=\"end\">\n";
        let text = String::from_utf8(header()[9..].to_vec()).unwrap();
        let text = text.replace("##FORMAT", &format!("{end}##FORMAT"));
        let mut bytes = b"BCF\x02\x01".to_vec();
        bytes.extend((text.len() as i32).to_le_bytes());
        bytes.extend(text.as_bytes());
        append(&mut bytes, 1, b"\x11\x03\x47,1,2", &[0x11, 4, 0x21, 2, 4]);
        let mut codec = BCF2Codec::new();
        let mut input = PositionalBufferedStream::new(&bytes[..]);
        codec.readHeader(&mut input).unwrap();
        let error = codec.decode(&mut input).unwrap_err().to_string();
        let expected = "class java.util.Arrays$ArrayList cannot be cast to class java.lang.String \
            (java.util.Arrays$ArrayList and java.lang.String are in module java.base of loader 'bootstrap')";
        assert_eq!(error, expected);

        let mut codec = VCFCodec::new();
        let lines: Vec<_> = text
            .trim_end_matches('\0')
            .lines()
            .map(str::to_owned)
            .collect();
        codec
            .parseHeaderFromLines(&lines[1..], VCFHeaderVersion::VCF4_2)
            .unwrap();
        let line = "one\t1\t.\tA\tG\t0\tPASS\tX=1,2\tGT\t0/1";
        let record = codec.decode(line).unwrap().unwrap();
        let error = record.getAttributeAsInt("X", 0).unwrap_err().to_string();
        assert_eq!(error, expected.replace("Arrays$ArrayList", "ArrayList"));
    }

    #[test]
    fn pool_decodes_bcf_but_keeps_genotypes_lazy() {
        let mut bytes = header();
        for pos in 1..=450 {
            append(
                &mut bytes,
                pos,
                INFO,
                if pos == 240 {
                    &[0x11, 127, 0x21, 2, 4]
                } else {
                    GT
                },
            );
        }
        let mut codec = BCF2Codec::new();
        let mut input = PositionalBufferedStream::new(&bytes[..]);
        codec.readHeader(&mut input).unwrap();
        for _ in 0..FIRST {
            codec
                .decode(&mut input)
                .unwrap()
                .getGenotypes()
                .decode()
                .unwrap();
        }
        let mut next = codec.bufferedScan().unwrap();
        let mut saved = Vec::new();
        for pos in FIRST as i32 + 1..=450 {
            // The ordinary decoder cannot supply this result. decode_blocks
            // checks that a speculative decode is inside an Ordered job.
            let record = next(&mut codec, &mut input).expect("pool result");
            assert_eq!(record.getStart(), pos);
            assert!(!record.hasAttribute("END"));
            assert!(!record.getAttributes().is_split());
            assert!(record.getGenotypes().isLazyWithData());
            if pos == 240 || pos == 101 {
                saved.push(record);
            }
        }
        assert!(input.isDone().unwrap());
        drop(next);
        drop(codec);
        let first = &saved[0];
        assert_eq!(
            first.getAttribute("X"),
            Some(&Value::List(vec!["a".into(), "".into(), "b".into()]))
        );
        let calls = first.getGenotypes();
        assert_eq!(
            calls
                .getUnparsedGenotypeData::<BCF2LazyData>()
                .unwrap()
                .bytes,
            GT
        );
        calls.decode().unwrap();
        assert!(!calls.isLazyWithData());
        let calls = saved[1].getGenotypes();
        for _ in 0..2 {
            assert_eq!(
                calls.decode().unwrap_err().getMessage(),
                Some("Index 127 out of bounds for length 4")
            );
            assert!(calls.isLazyWithData());
        }
    }

    #[test]
    fn the_pool_decodes_what_the_caller_needed() {
        let one = b"\ts\n\0";
        let two = b"\ta\tb\n\0";
        let mut bytes = header();
        bytes.truncate(bytes.len() - one.len());
        bytes.extend(two);
        let length = bytes.len() as i32 - 9;
        bytes[5..9].copy_from_slice(&length.to_le_bytes());
        for pos in 1..=450 {
            let start = bytes.len();
            // The second genotype of one record has an allele that does not exist.
            let last = if pos == 240 { 40 } else { 4 };
            append(&mut bytes, pos, INFO, &[0x11, 3, 0x21, 2, 4, 2, last]);
            bytes[start + 28] = 2;
        }
        for (info, calls) in [(true, true), (true, false), (false, true), (false, false)] {
            let mut codec = BCF2Codec::new();
            let mut input = PositionalBufferedStream::new(&bytes[..]);
            codec.readHeader(&mut input).unwrap();
            let look = |record: &VariantContext| {
                assert!(!info || record.getAttribute("X").is_some());
                assert!(!calls || record.getStart() == 240 || record.getNoCallCount().is_ok());
            };
            for _ in 0..FIRST {
                look(&codec.decode(&mut input).unwrap());
            }
            let mut plain = BCF2Codec::new();
            let mut again = PositionalBufferedStream::new(&bytes[..]);
            plain.readHeader(&mut again).unwrap();
            for _ in 0..FIRST {
                plain.decode(&mut again).unwrap();
            }
            let mut next = codec.bufferedScan().unwrap();
            for pos in FIRST as i32 + 1..=450 {
                let record = next(&mut codec, &mut input).expect("pool result");
                assert_eq!(record.getAttributes().is_split(), info);
                assert!(record.getGenotypes().isLazyWithData());
                let expected = plain.decode(&mut again).unwrap();
                let shown = |record: &VariantContext| {
                    record.toStringDecodeGenotypes().map_err(|e| e.to_string())
                };
                assert_eq!(shown(&record), shown(&expected));
                assert_eq!(shown(&record).is_err(), pos == 240);
            }
            assert!(next(&mut codec, &mut input).is_none());
        }
    }

    #[test]
    fn nested_scan_stays_synchronous_and_failed_frame_is_replayed() {
        use crate::htsjdk::samtools::util::parallelism::Ordered;

        let mut bytes = header();
        append(&mut bytes, 1, INFO, GT);
        append(&mut bytes, 2, &[0x11, 1, 0x11, 8], GT);
        append(&mut bytes, 3, INFO, GT);
        let mut jobs = Ordered::new();
        let nested = bytes.clone();
        jobs.submit(move || {
            let mut codec = BCF2Codec::new();
            let mut input = PositionalBufferedStream::new(&nested[..]);
            codec.readHeader(&mut input).unwrap();
            assert!(codec.bufferedScan::<&[u8]>().is_none());
            codec.decode(&mut input).unwrap().getStart()
        });
        assert_eq!(jobs.take(), Some(1));

        let mut codec = BCF2Codec::new();
        let mut input = PositionalBufferedStream::new(&bytes[..]);
        codec.readHeader(&mut input).unwrap();
        let mut next = codec.bufferedScan().unwrap();
        assert_eq!(next(&mut codec, &mut input).unwrap().getStart(), 1);
        let before = input.getPosition();
        assert!(next(&mut codec, &mut input).is_none());
        assert_eq!(input.getPosition(), before);
        assert_eq!(codec.record_no, 1);
        let err = codec.decode(&mut input).unwrap_err();
        assert_eq!(err.className(), "htsjdk.tribble.TribbleException");
        assert_eq!(codec.record_no, 2);
        assert_eq!(codec.pos, 2);
    }

    #[test]
    fn the_pool_pauses_while_frames_are_left_to_the_caller() {
        // Two filters are left to the caller.
        let mut bytes = header();
        let filters = |file: &mut Vec<u8>, pos: i32| {
            let start = file.len();
            append(file, pos, INFO, GT);
            let at = start + 8 + 24 + 6;
            assert_eq!(file[at..at + 2], [0x11, 0]);
            file.splice(at..at + 2, [0x21, 0, 0]);
            file[start] += 1;
        };
        let count = 64 * (PAUSE as i32 + 4);
        for pos in 1..=count {
            filters(&mut bytes, pos);
        }
        for pos in count + 1..=count + 1000 {
            append(&mut bytes, pos, INFO, GT);
        }
        let mut codec = BCF2Codec::new();
        let mut input = PositionalBufferedStream::new(&bytes[..]);
        codec.readHeader(&mut input).unwrap();
        let mut ahead = Ahead {
            jobs: Batches::new(),
            records: Vec::new().into_iter(),
            pending: 0,
            direct: 0,
            needed: Needed {
                info: false,
                calls: false,
            },
        };
        let mut from_pool = Vec::new();
        let mut paused = 0;
        for pos in 1..=count + 1000 {
            assert!(!input.isDone().unwrap());
            let record = ahead.next(&mut codec, &mut input);
            paused += usize::from(ahead.direct > 0);
            from_pool.push(record.is_some());
            let record = record.unwrap_or_else(|| codec.decode(&mut input).unwrap());
            assert_eq!(record.getStart(), pos);
            assert_eq!(codec.record_no, pos);
        }
        assert!(input.isDone().unwrap());
        assert!(!from_pool[..count as usize].contains(&true));
        assert!(paused >= 63 * PAUSE, "{paused}");
        assert!(from_pool.ends_with(&[true; 500]));
    }

    #[test]
    fn a_file_ends_with_the_same_error() {
        use crate::htsjdk::variant::vcf::{VCFFileReader, VCFReader};

        // A damaged value, INFO without a header line, and genotypes that are cut off
        let damaged = [
            (&[0x11, 1, 0x1f][..], 0),
            (&[0x11, 1, 0x11, 8], 0),
            (INFO, 2),
        ];
        let first = FIRST as i32;
        for (k, (info, cut)) in damaged.into_iter().enumerate() {
            for damaged in [first - 1, first, first + 1, first + 2, 400, 900] {
                let mut bytes = header();
                for pos in 1..=900 {
                    let bad = pos == damaged;
                    append(&mut bytes, pos, if bad { info } else { INFO }, GT);
                    bytes.truncate(bytes.len() - if bad { cut } else { 0 });
                }
                let name = format!("bcf-error-{k}-{damaged}-{}.bcf", std::process::id());
                let path = std::env::temp_dir().join(name);
                std::fs::write(&path, bytes).unwrap();
                let trace = |ahead: bool| {
                    let mut reader = VCFFileReader::withRequirement(&path, false).unwrap();
                    let rows = if ahead {
                        reader.streamingIterator()
                    } else {
                        reader.iterator()
                    };
                    let mut seen = Vec::new();
                    for row in rows.unwrap() {
                        seen.push(match row {
                            Ok(record) => {
                                record.getGenotypes().decode().unwrap();
                                record.toString().unwrap()
                            }
                            Err(error) => error.to_string(),
                        });
                    }
                    seen
                };
                let expected = trace(false);
                let last = expected.last().unwrap();
                let source = format!(", for input source: {}", path.display());
                assert_eq!(
                    last.replace("file://", "").ends_with(&source),
                    k != 0,
                    "{last}"
                );
                assert!(
                    (damaged as usize - 1..=damaged as usize + 1).contains(&expected.len()),
                    "{k} {damaged}: {}",
                    expected.len()
                );
                assert_eq!(trace(true), expected, "{k} {damaged}");
                std::fs::remove_file(path).unwrap();
            }
        }
    }

    #[test]
    fn checked_info_values_match_the_typed_decoder() {
        let dictionary = Arc::new(Dictionary::from(vec![Field {
            name: "X".into(),
            flag: Some(false),
            end: false,
        }]));
        for descriptor in 0..=255 {
            let mut bytes = vec![0x11, 0, descriptor, 0x11, 5];
            bytes.extend(0..64);
            let Some(info) = CheckedInfo::check(&bytes, &dictionary, 1) else {
                continue;
            };
            let mut decoder = BCF2Decoder::fromRecordBytes(&bytes[2..]);
            let expected = decoder.decodeTypedValue().unwrap();
            let attrs = VariantAttributes::from_bcf(info);
            assert_eq!(attrs.get("X"), Some(&expected), "{descriptor}");
        }
        for short in [
            &[0x13, 0, 0][..],
            &[0x14],
            &[0xf7, 0x11, 128],
            &[0xf1, 0x13, 0, 0, 0, 1],
        ] {
            let mut bytes = vec![0x11, 0];
            bytes.extend(short);
            assert!(CheckedInfo::check(&bytes, &dictionary, 1).is_none());
        }
    }
}
