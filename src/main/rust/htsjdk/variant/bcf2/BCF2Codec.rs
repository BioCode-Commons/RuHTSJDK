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
    // At most 4096 entries per codec, never retained by a returned record.
    info_flags: Vec<Option<bool>>,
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
        // A failed header can replace the metadata before a dictionary
        // is installed. Do not carry the prior lookup across that boundary.
        self.info_flags.clear();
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
        self.dictionary = BCF2Utils::makeDictionary(header).into();
        if self.dictionary.is_empty() {
            return Err(self.error("Dictionary header element was absent or empty"));
        }
        self.fields = BCF2GenotypeFieldDecoders::new(header);
        self.info_flags = vec![None; self.dictionary.len().min(4096)];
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
    fn read_block<R: Read>(
        &mut self,
        size: i32,
        input: &mut PositionalBufferedStream<R>,
    ) -> Result<(), Error> {
        // The site and lazy genotype payloads keep their own storage.
        // Only complete in-buffer blocks skip Vec growth and repeated
        // short reads. Negative or incomplete sizes use the original path.
        if let Some(bytes) = usize::try_from(size)
            .ok()
            .and_then(|count| input.take_buffered(count))
        {
            self.decoder.setRecordBytes(bytes);
            return Ok(());
        }
        self.decoder.read_file_block(size, input)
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
        let genotype_size = self.read_site(input)?;
        self.decode_site(input, genotype_size)
    }
    fn read_site<R: Read>(
        &mut self,
        input: &mut PositionalBufferedStream<R>,
    ) -> Result<i32, Error> {
        self.record_no = self.record_no.wrapping_add(1);
        let size_error = |_: Error| Error::tribble("Failed to read BCF file");
        let sites_size = self.decoder.readBlockSize(input).map_err(size_error)?;
        let genotype_size = self.decoder.readBlockSize(input).map_err(size_error)?;
        self.read_block(sites_size, input)?;
        Ok(genotype_size)
    }
    fn decode_site<R: Read>(
        &mut self,
        input: &mut PositionalBufferedStream<R>,
        genotype_size: i32,
    ) -> Result<VariantContext, Error> {
        let mut builder = Builder::new();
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
            let allele = if let Some(base) = self.decoder.take_literal_base() {
                Allele::createByte(base, index == 0)
            } else {
                // BCF2Codec calls Allele.create(String, boolean). A null string
                // fails at getBytes(), before the byte-array overload runs.
                let text = self.string()?.ok_or_else(|| {
                    Error::null("Cannot invoke \"String.getBytes()\" because \"bases\" is null")
                })?;
                Allele::create(text, index == 0)
            }
            .map_err(|e| Error::new(e.className(), e.getMessage()))?;
            alleles.push(allele);
        }
        builder.alleles(alleles.clone());
        self.decode_filter(&mut builder)?;
        let mut attributes = VariantAttributes::with_capacity(n_info as usize);
        let mut keys = Vec::with_capacity(n_info as usize);
        // Preserve separate owned keys for the map and Java traversal.
        // Only cleared string allocations from a completed write are reused.
        let mut spare = VariantContext::takeInfoKeyBuffers(n_info as usize);
        let mut copy_key = |key: &str| {
            let Some(mut copy) = spare.pop() else {
                return key.to_owned();
            };
            debug_assert!(copy.is_empty());
            copy.push_str(key);
            copy
        };
        for _ in 0..n_info {
            let (index, key, value) = if let Some((index, value)) =
                self.decoder.take_inline_info(self.dictionary.len())
            {
                (index, self.dictionary[index as usize].as_str(), value)
            } else {
                let index = Self::decode_offset(&mut self.decoder)?;
                let key = Self::lookup(&self.dictionary, index)?;
                (index, key, self.decoder.decodeTypedValue()?)
            };
            // Keep the FORMAT-before-INFO lookup after reading the value.
            // Only successful lookups for this immutable header are reused.
            let flag = match self.info_flags.get_mut(index as usize) {
                Some(Some(flag)) => *flag,
                slot => {
                    let field = VariantContextUtils::getMetaDataForField(&header, key)?;
                    let flag = field.getType() == VCFHeaderLineType::Flag;
                    if let Some(slot) = slot {
                        *slot = Some(flag);
                    }
                    flag
                }
            };
            let value = if flag { Value::Boolean(true) } else { value };
            if attributes.insert(copy_key(key), value).is_none() {
                keys.push(copy_key(key));
            }
        }
        builder.decoded_attributes(attributes, keys, n_info as usize);
        if n_fields < 0 || !alleles.first().is_some_and(Allele::isReference) {
            return Err(self.error(format!("Sites info is malformed: nFormatFields = {n_fields}, nSamples = {samples}, alleles = {}",Value::Alleles(alleles))));
        }
        self.read_block(genotype_size, input)?;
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

// The binary copy path retains the Tribble iterator's own one-record
// lookahead. It can decline an entire header or a single site without
// seeking or changing the codec's position or error counters.
pub(crate) mod transfer {
    use super::{BCF2Codec as Decoder, Error};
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
    mod text {
        use super::{short_string, word, BCF2Utils, Count, Kind, VCFHeader, VariantContext};
        use crate::htsjdk::variant::vcf::VCFEncoder;
        struct Field {
            name: String,
            count: usize,
            rank: usize,
        }
        struct Columns {
            fields: Vec<Option<Field>>,
            samples: usize,
        }
        impl Columns {
            pub(super) fn new(source: &VCFHeader, out: &VCFHeader) -> Option<Self> {
                if !source.samplesWereAlreadySorted()
                    || !source.hasGenotypingData()
                    || source.getNGenotypeSamples() > 0x000f_ffff
                    || source.getGenotypeSamples() != out.getGenotypeSamples()
                    || source.getMetaDataInSortedOrder().ok()?
                        != out.getMetaDataInSortedOrder().ok()?
                {
                    return None;
                }
                let dictionary = BCF2Utils::makeDictionary(source);
                if dictionary.len() > 128 || dictionary != BCF2Utils::makeDictionary(out) {
                    return None;
                }
                // Order by the genotype key followed by the remaining field names.
                // Restrict to ASCII so this order also matches Java string order.
                let mut fields: Vec<Option<Field>> = dictionary
                    .iter()
                    .map(|key| {
                        let header = source.getFormatHeaderLine(key)?;
                        if key.is_empty()
                            || !key
                                .bytes()
                                .all(|x| x.is_ascii_alphanumeric() || matches!(x, b'.' | b'_'))
                        {
                            return None;
                        }
                        let count = match (key.as_str(), header.getType(), header.getCountType()) {
                            ("GT", Kind::String, Count::INTEGER)
                                if header.getCount().ok()? == 1 =>
                            {
                                2
                            }
                            ("AD", Kind::Integer, Count::R) => 2,
                            ("PL", Kind::Integer, Count::G) => 3,
                            ("GT" | "AD" | "PL" | "FT" | "GL", _, _) => return None,
                            (_, Kind::Integer, Count::INTEGER) if header.getCount().ok()? == 1 => 1,
                            _ => return None,
                        };
                        Some(Field {
                            name: key.to_owned(),
                            count,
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
                    samples: source.getGenotypeSamples().len(),
                })
            }
            // Only exact, complete numeric genotype arrays are eligible. A missing
            // value, unsupported field or truncated block requires normal parsing.
            pub(super) fn append(
                &self,
                data: &[u8],
                fields: usize,
                result: &mut String,
            ) -> Option<()> {
                if !(1..=16).contains(&fields) {
                    return None;
                }
                let mut data = data;
                let mut order = [(0usize, 0usize, &[][..]); 16];
                let mut used = 0u128;
                for slot in &mut order[..fields] {
                    let [0x11, index, descriptor, tail @ ..] = data else {
                        return None;
                    };
                    let i = usize::from(*index);
                    let key = self.fields.get(i)?.as_ref()?;
                    let bit = 1u128 << key.rank;
                    if used & bit != 0 || usize::from(descriptor >> 4) != key.count {
                        return None;
                    }
                    used |= bit;
                    let width = match descriptor & 15 {
                        1 => 1,
                        2 => 2,
                        3 => 4,
                        _ => return None,
                    };
                    if key.rank == 0 && width != 1 {
                        return None;
                    }
                    let n = self.samples * key.count * width;
                    *slot = (i, width, tail.get(..n)?);
                    data = &tail[n..];
                }
                if !data.is_empty() || used & 1 == 0 {
                    return None;
                }
                let order = &mut order[..fields];
                order.sort_unstable_by_key(|(i, ..)| {
                    self.fields[*i].as_ref().expect("checked field").rank
                });
                result.push_str("\tGT");
                for &(i, ..) in &order[1..] {
                    result.push(':');
                    result.push_str(&self.fields[i].as_ref()?.name);
                }
                let call = |code: u8| match code >> 1 {
                    0 => Some('.'),
                    1 => Some('0'),
                    2 => Some('1'),
                    _ => None,
                };
                for (s, alleles) in order[0].2.as_chunks::<2>().0.iter().enumerate() {
                    result.push('\t');
                    result.push(call(alleles[0])?);
                    result.push(if alleles[1] & 1 == 0 { '/' } else { '|' });
                    result.push(call(alleles[1])?);
                    for &(i, width, raw) in &order[1..] {
                        let field = self.fields[i].as_ref()?;
                        let stride = field.count * width;
                        for (j, col) in raw[s * stride..(s + 1) * stride]
                            .chunks_exact(width)
                            .enumerate()
                        {
                            let v = match col {
                                [a] => i32::from(*a as i8),
                                [a, b] => i32::from(i16::from_le_bytes([*a, *b])),
                                [a, b, c, d] => i32::from_le_bytes([*a, *b, *c, *d]),
                                _ => return None,
                            };
                            // VCF output caps GQ. Let the normal formatter apply that rule.
                            if v < 0
                                || (v
                                    > crate::htsjdk::variant::vcf::VCFConstants::MAX_GENOTYPE_QUAL
                                    && field.name == "GQ")
                            {
                                return None;
                            }
                            result.push(if j == 0 { ':' } else { ',' });
                            unsigned(result, v as u32);
                        }
                    }
                }
                Some(())
            }
        }

        fn unsigned(out: &mut String, mut value: u32) {
            // Numeric genotype fields are commonly shorter than a machine
            // word. Append validated decimal pairs without constructing and
            // validating a temporary UTF-8 buffer for each small integer.
            const PAIRS: [&str; 100] = [
                "00", "01", "02", "03", "04", "05", "06", "07", "08", "09",
                "10", "11", "12", "13", "14", "15", "16", "17", "18", "19",
                "20", "21", "22", "23", "24", "25", "26", "27", "28", "29",
                "30", "31", "32", "33", "34", "35", "36", "37", "38", "39",
                "40", "41", "42", "43", "44", "45", "46", "47", "48", "49",
                "50", "51", "52", "53", "54", "55", "56", "57", "58", "59",
                "60", "61", "62", "63", "64", "65", "66", "67", "68", "69",
                "70", "71", "72", "73", "74", "75", "76", "77", "78", "79",
                "80", "81", "82", "83", "84", "85", "86", "87", "88", "89",
                "90", "91", "92", "93", "94", "95", "96", "97", "98", "99",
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
                out.push_str(&VariantContext::format_decimal(phred, 2));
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
                if source.getGenotypeSamples().windows(2).any(|names| {
                    names[0].encode_utf16().cmp(names[1].encode_utf16()) != std::cmp::Ordering::Less
                }) {
                    return None;
                }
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
                self.samples.append(calls, usize::from(site[23]), dst)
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
        pub(crate) fn describe(self) -> String {
            let vc = match self.original {
                Diagnostic::Binary(site, decoder) => {
                    let mut codec = decoder.borrow_mut();
                    codec.decoder.setRecordBytes(site);
                    let mut input = PositionalBufferedStream::new(self.calls.as_slice());
                    codec.decode_site(&mut input, self.calls.len() as i32).ok()
                }
                Diagnostic::Text(line, decoder) => {
                    let mut codec = decoder.borrow_mut();
                    codec
                        .decode(&line)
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
    impl Feature for Encoded {}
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
    impl Feature for Record {}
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
                    let original = codec.decoder.takeRecordBytes();
                    codec.read_block(length, source)?;
                    let calls = codec.decoder.takeRecordBytes();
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
                                .decode_site(&mut input, length)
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
                .decode_site(source, length)
                .map(|v| Record::Parsed(Box::new(v)))
        }
    }
    impl BinaryFeatureCodec for BCF2Codec {
        fn decodeBinary<R: Read>(
            &mut self,
            source: &mut PositionalBufferedStream<R>,
        ) -> io::Result<Option<Record>> {
            self.next(source).map(Some).map_err(io::Error::other)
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
            codec.install_header(header).map_err(io::Error::other)?;
            codec.decoder.setRecordBytes(self.site.clone());
            let mut input = PositionalBufferedStream::new(self.calls.as_slice());
            codec
                .decode_site(&mut input, self.calls.len() as i32)
                .map_err(io::Error::other)
        }
    }

    // Preserve the binary codec name in Tribble errors, including the
    // rejection of Tabix indices on a binary stream.
    pub(crate) mod sites {
        use super::{
            io, Arc, BinaryFeatureCodec, Diagnostic, FeatureCodec, FeatureCodecHeader, Plan,
            PositionalBufferedStream, Read, Record, SourceRow, VCFHeader,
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
                let item = match self.inner.next(source).map_err(io::Error::other)? {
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
                                .decode_site(&mut input, raw.calls.len() as i32)
                                .map_err(io::Error::other)?;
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
