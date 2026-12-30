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

//! Data-series descriptors and the separate writer-side compressor assignments.
//! Compression methods belong to blocks, so a deserialized map has no assigned
//! compressors. Descriptors remain usable even when a codec is unavailable.
#![allow(non_snake_case)]
use super::{
    block::{Block, BlockCompressionMethod as Method},
    CRAMCodecModelContext as Context, CRAMEncodingStrategy, CompressorCache, CompressorDescriptor,
    DataSeries, DataSeriesType, EncodingDescriptor, EncodingID, TrialCandidatesMap,
};
use crate::htsjdk::samtools::{
    cram::{
        compression::{
            nametokenisation::NameTokenisationDecode, range::RangeParams, rans::RANSOrder,
            ExternalCompressor, TrialCompressor,
        },
        encoding::{
            external::{
                ByteArrayStopEncoding, ExternalByteEncoding, ExternalIntegerEncoding,
                ExternalLongEncoding,
            },
            CRAMEncoding,
        },
        io::{CRAMByteWriter, CramInput, InputStreamUtils, ITF8},
    },
    util::decode_utf8,
};
use std::{
    borrow::Cow,
    cell::{Ref, RefCell, RefMut},
    collections::BTreeMap,
    fmt,
    io::{self, ErrorKind, Write},
    rc::Rc,
};

type Compressor = Rc<dyn ExternalCompressor>;

/// A clone is another handle to the same encoding map, including its
/// descriptors, assignments and codec history. Release descriptor guards
/// before changing a data series through another handle. Adding a tag
/// compressor does not need a mutable borrow of the descriptor table.
#[derive(Clone)]
pub struct CompressionHeaderEncodingMap {
    entries: Rc<RefCell<BTreeMap<DataSeries, EncodingDescriptor>>>,
    compressors: Rc<RefCell<BTreeMap<i32, Compressor>>>,
    cache: Rc<RefCell<CompressorCache>>,
}
impl CompressionHeaderEncodingMap {
    pub const DATASERIES_NOT_READ_BY_HTSJDK: &'static [DataSeries] =
        &[DataSeries::TC_TagCount, DataSeries::TN_TagNameAndType];
    fn empty() -> Self {
        Self {
            entries: Rc::default(),
            compressors: Rc::default(),
            cache: Rc::default(),
        }
    }
    pub fn new<M>(strategy: &CRAMEncodingStrategy<M>) -> io::Result<Self> {
        let map = strategy.getCompressorMap().ok_or_else(|| {
            invalid("Encoding strategy must have a compressor map cannot be null.")
        })?;
        let mut out = Self::empty();
        for (&series, descriptor) in map {
            let codec =
                out.buildCompressor(series, descriptor, strategy.getTrialCandidatesMap())?;
            match series {
                DataSeries::RN_ReadName | DataSeries::IN_Insertion | DataSeries::SC_SoftClip => {
                    let delimiter = if series == DataSeries::RN_ReadName
                        && descriptor.method() == Method::NAME_TOKENISER
                    {
                        NameTokenisationDecode::NAME_SEPARATOR as i8
                    } else {
                        b'\t' as i8
                    };
                    let encoding =
                        ByteArrayStopEncoding::new(delimiter, series.getExternalBlockContentId());
                    out.putExternalEncoding(series, encoding.toEncodingDescriptor()?, codec)?;
                }
                _ => out.putDefaultExternalEncoding(series, codec)?,
            }
        }
        Ok(out)
    }
    fn buildCompressor(
        &mut self,
        series: DataSeries,
        descriptor: &CompressorDescriptor,
        trial_map: Option<&TrialCandidatesMap>,
    ) -> io::Result<Compressor> {
        let primary = self.compressor(descriptor)?;
        let Some(trials) = trial_map
            .and_then(|m| m.get(&series))
            .filter(|v| !v.is_empty())
        else {
            return Ok(primary);
        };
        let mut candidates = Vec::with_capacity(trials.len() + 1);
        candidates.push(primary);
        for desc in trials.iter() {
            candidates.push(self.compressor(desc)?);
        }
        Ok(Rc::new(TrialCompressor::new(candidates)?))
    }
    fn compressor(&mut self, d: &CompressorDescriptor) -> io::Result<Compressor> {
        match self
            .cache
            .borrow_mut()
            .getCompressorForMethod(d.method(), d.arg())
        {
            Err(e) if e.kind() == ErrorKind::Unsupported => Ok(Rc::new(UnavailableCodec {
                method: d.method(),
                reason: e.to_string(),
            })),
            other => other,
        }
    }
    pub fn fromInputStream(input: &mut (impl CramInput + ?Sized)) -> io::Result<Self> {
        Self::fromInputStreamWithWarning(input, |msg| eprintln!("{msg}"))
    }
    pub fn fromInputStreamWithWarning(
        input: &mut (impl CramInput + ?Sized),
        mut warn: impl FnMut(&str),
    ) -> io::Result<Self> {
        let bytes = read_map(input)?;
        let mut data = bytes.as_slice();
        let count = ITF8::readUnsignedITF8Buffer(&mut data)?;
        let out = Self::empty();
        for _ in 0..count {
            let name = decode_utf8(take(&mut data, 2)?.to_vec());
            let ds = DataSeries::byCanonicalName(&name)
                .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
            let descriptor = read_descriptor(&mut data)?;
            if Self::DATASERIES_NOT_READ_BY_HTSJDK.contains(&ds) {
                warn(&format!("Ignoring obsolete CRAM dataseries: {name}"));
            } else {
                out.entries.borrow_mut().insert(ds, descriptor);
            }
        }
        Ok(out)
    }
    pub fn putTagBlockCompression(&mut self, id: i32, codec: Compressor) -> io::Result<()> {
        if DataSeries::values()
            .iter()
            .any(|ds| ds.getExternalBlockContentId() == id)
        {
            return Err(invalid(format!(
                "tagID {id} overlaps with data series content ID"
            )));
        }
        self.compressors.borrow_mut().insert(id, codec);
        Ok(())
    }
    pub fn getEncodingDescriptorForDataSeries(
        &self,
        series: DataSeries,
    ) -> Option<Ref<'_, EncodingDescriptor>> {
        Ref::filter_map(self.entries.borrow(), |m| m.get(&series)).ok()
    }
    pub fn getEncodingDescriptorForDataSeriesMut(
        &mut self,
        series: DataSeries,
    ) -> Option<RefMut<'_, EncodingDescriptor>> {
        RefMut::filter_map(self.entries.borrow_mut(), |m| m.get_mut(&series)).ok()
    }
    pub fn getExternalIDs(&self) -> Vec<i32> {
        self.compressors.borrow().keys().copied().collect()
    }
    pub fn createCompressedBlockForStream(
        &self,
        context: Option<&Context>,
        content_id: i32,
        bytes: &[u8],
    ) -> io::Result<Block> {
        let codec=self.compressors.borrow().get(&content_id).cloned().ok_or_else(||invalid("Cannot invoke \"htsjdk.samtools.cram.compression.ExternalCompressor.compress(byte[], htsjdk.samtools.cram.structure.CRAMCodecModelContext)\" because \"compressor\" is null"))?;
        let raw_len = bytes.len() as i32;
        let compressed = codec.compress(bytes, context)?;
        // TrialCompressor only knows its method after compression.
        Block::createExternalBlock(
            codec.getMethod()?,
            content_id,
            compressed.into_owned(),
            raw_len,
        )
    }
    pub fn createCompressedBlockForWriter(
        &self,
        context: Option<&Context>,
        content_id: i32,
        writer: &CRAMByteWriter,
    ) -> io::Result<Block> {
        self.createCompressedBlockForStream(context, content_id, &writer.toByteArray())
    }
    pub fn write(&self, out: &mut (impl Write + ?Sized)) -> io::Result<()> {
        const MAX: usize = 100 * 1024;
        let mut data = Vec::new();
        let entries = self.entries.borrow();
        let count = entries
            .values()
            .filter(|v| v.getEncodingID() != EncodingID::NULL)
            .count();
        ITF8::writeUnsignedITF8(count as i32, &mut data)?;
        for (&series, params) in entries.iter() {
            if params.getEncodingID() == EncodingID::NULL {
                continue;
            }
            if params.getEncodingParameters().len() > MAX.saturating_sub(data.len()) {
                return Err(invalid("BufferOverflowException"));
            }
            data.extend_from_slice(series.getCanonicalName().as_bytes());
            write_descriptor(&mut data, params)?;
            if data.len() > MAX {
                return Err(invalid("BufferOverflowException"));
            }
        }
        drop(entries);
        write_map(out, &data)
    }
    pub fn getBestExternalCompressor<M>(
        &mut self,
        bytes: &[u8],
        strategy: &CRAMEncodingStrategy<M>,
    ) -> io::Result<Compressor> {
        let mut cache = self.cache.borrow_mut();
        let gzip =
            cache.getCompressorForMethod(Method::GZIP, strategy.getGZIPCompressionLevel())?;
        let g = gzip.compress(bytes, None)?.len();
        let zero = cache.getCompressorForMethod(Method::RANSNx16, 0)?;
        let z = zero.compress(bytes, None)?.len();
        let one = cache.getCompressorForMethod(Method::RANSNx16, 1)?;
        let o = one.compress(bytes, None)?.len();
        // Ties favor order zero, followed by order one.
        Ok(if z <= o && z <= g {
            zero
        } else if o <= g {
            one
        } else {
            gzip
        })
    }
    /// The overload that chooses a single external encoding by value type.
    pub fn putDefaultExternalEncoding(
        &mut self,
        series: DataSeries,
        codec: Compressor,
    ) -> io::Result<()> {
        let id = series.getExternalBlockContentId();
        let d = match series.getType() {
            DataSeriesType::BYTE | DataSeriesType::BYTE_ARRAY => {
                ExternalByteEncoding::new(id).toEncodingDescriptor()?
            }
            DataSeriesType::INT => ExternalIntegerEncoding::new(id).toEncodingDescriptor()?,
            DataSeriesType::LONG => ExternalLongEncoding::new(id).toEncodingDescriptor()?,
        };
        self.putExternalEncoding(series, d, codec)
    }
    pub fn putCoreEncoding(
        &mut self,
        series: DataSeries,
        descriptor: EncodingDescriptor,
    ) -> io::Result<()> {
        if descriptor.getEncodingID().isExternalEncoding() {
            return Err(invalid(
                "Attempt to use an external encoding as a core encoding",
            ));
        }
        self.putEncoding(series, descriptor);
        self.compressors
            .borrow_mut()
            .remove(&series.getExternalBlockContentId());
        Ok(())
    }
    fn putEncoding(&self, series: DataSeries, descriptor: EncodingDescriptor) {
        self.entries.borrow_mut().insert(series, descriptor);
    }
    pub fn putExternalEncoding(
        &mut self,
        series: DataSeries,
        descriptor: EncodingDescriptor,
        codec: Compressor,
    ) -> io::Result<()> {
        if !descriptor.getEncodingID().isExternalEncoding() {
            return Err(invalid(
                "Attempt to use an external encoding as a core encoding",
            ));
        }
        self.putEncoding(series, descriptor);
        self.compressors
            .borrow_mut()
            .insert(series.getExternalBlockContentId(), codec);
        Ok(())
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into().is_some_and(|other| {
            if Rc::ptr_eq(&self.entries, &other.entries) {
                return true;
            }
            let lhs = self.compressors.borrow();
            let rhs = other.compressors.borrow();
            self.entries == other.entries
                && lhs.len() == rhs.len()
                && lhs
                    .iter()
                    .all(|(id, c)| rhs.get(id).is_some_and(|rhs| c.equals(Some(rhs.as_ref()))))
        })
    }
    pub fn hashCode(&self) -> i32 {
        let entries = self.entries.borrow().iter().fold(0i32, |h, (k, v)| {
            h.wrapping_add(k.hashCode() ^ v.hashCode())
        });
        let codecs = self
            .compressors
            .borrow()
            .iter()
            .fold(0i32, |h, (k, v)| h.wrapping_add(*k ^ v.hashCode()));
        entries.wrapping_mul(31).wrapping_add(codecs)
    }
}

// Keep profile metadata intact for header operations without substituting
// another compression method for a codec absent from this build.
struct UnavailableCodec {
    method: Method,
    reason: String,
}
impl fmt::Display for UnavailableCodec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.method.fmt(f)
    }
}
impl ExternalCompressor for UnavailableCodec {
    fn compress<'a>(&self, _: &'a [u8], _: Option<&Context>) -> io::Result<Cow<'a, [u8]>> {
        Err(io::Error::new(ErrorKind::Unsupported, self.reason.clone()))
    }
    fn uncompress<'a>(&self, _: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
        Err(io::Error::new(ErrorKind::Unsupported, self.reason.clone()))
    }
    fn getMethod(&self) -> io::Result<Method> {
        Ok(self.method)
    }
}

pub(super) fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, reason.into())
}
pub(super) fn take<'a>(data: &mut &'a [u8], n: i32) -> io::Result<&'a [u8]> {
    let len = usize::try_from(n).map_err(|_| invalid(n.to_string()))?;
    let (part, rest) = data
        .split_at_checked(len)
        .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "BufferUnderflowException"))?;
    *data = rest;
    Ok(part)
}
pub(super) fn read_descriptor(data: &mut &[u8]) -> io::Result<EncodingDescriptor> {
    let code = take(data, 1)?[0] as i8;
    let values = EncodingID::values();
    let id = *values.get(code as usize).ok_or_else(|| {
        invalid(format!(
            "Index {code} out of bounds for length {}",
            values.len()
        ))
    })?;
    let n = ITF8::readUnsignedITF8Buffer(data)?;
    Ok(EncodingDescriptor::new(id, take(data, n)?.to_vec()))
}
pub(super) fn write_descriptor(
    out: &mut Vec<u8>,
    descriptor: &EncodingDescriptor,
) -> io::Result<()> {
    out.push(descriptor.getEncodingID().getId() as u8);
    let params = descriptor.getEncodingParameters();
    ITF8::writeUnsignedITF8(params.len() as i32, out)?;
    out.extend_from_slice(params);
    Ok(())
}
pub(super) fn read_map(input: &mut (impl CramInput + ?Sized)) -> io::Result<Vec<u8>> {
    let n = ITF8::readUnsignedITF8(input)?;
    let n = usize::try_from(n).map_err(|_| invalid(n.to_string()))?;
    // A corrupt length must not cause a multi-gigabyte allocation on short input.
    let mut bytes = Vec::new();
    while bytes.len() < n {
        let start = bytes.len();
        let count = (n - start).min(128 * 1024);
        bytes.resize(start + count, 0);
        InputStreamUtils::readFullyRange(input, &mut bytes, start as i32, count as i32)?;
    }
    Ok(bytes)
}
pub(super) fn write_map(out: &mut (impl Write + ?Sized), data: &[u8]) -> io::Result<()> {
    ITF8::writeUnsignedITF8(data.len() as i32, out)?;
    out.write_all(data)
}

// These private helpers are retained for source correspondence. The Java
// constructor uses the profile map directly, including trial compressors.
#[allow(
    dead_code,
    reason = "These private HTSJDK methods have no production callers"
)]
impl CompressionHeaderEncodingMap {
    fn putExternalByteArrayStopTabGzipEncoding<M>(
        &mut self,
        strategy: &CRAMEncodingStrategy<M>,
        series: DataSeries,
    ) -> io::Result<()> {
        let descriptor =
            ByteArrayStopEncoding::new(b'\t' as i8, series.getExternalBlockContentId())
                .toEncodingDescriptor()?;
        let codec = self.compressor(&CompressorDescriptor::withArg(
            Method::GZIP,
            strategy.getGZIPCompressionLevel(),
        ))?;
        self.putExternalEncoding(series, descriptor, codec)
    }
    fn putByteArrayStopNameTokEncoding<M>(
        &mut self,
        _strategy: &CRAMEncodingStrategy<M>,
        series: DataSeries,
    ) -> io::Result<()> {
        let descriptor = ByteArrayStopEncoding::new(
            NameTokenisationDecode::NAME_SEPARATOR as i8,
            series.getExternalBlockContentId(),
        )
        .toEncodingDescriptor()?;
        let codec = self.compressor(&CompressorDescriptor::withArg(Method::NAME_TOKENISER, 0))?;
        self.putExternalEncoding(series, descriptor, codec)
    }
    fn putExternalGzipEncoding<M>(
        &mut self,
        strategy: &CRAMEncodingStrategy<M>,
        series: DataSeries,
    ) -> io::Result<()> {
        let codec = self.compressor(&CompressorDescriptor::withArg(
            Method::GZIP,
            strategy.getGZIPCompressionLevel(),
        ))?;
        self.putDefaultExternalEncoding(series, codec)
    }
    fn putExternalRansOrderOneEncoding(&mut self, series: DataSeries) -> io::Result<()> {
        let codec = self.compressor(&CompressorDescriptor::withArg(
            Method::RANSNx16,
            RANSOrder::ONE.ordinal(),
        ))?;
        self.putDefaultExternalEncoding(series, codec)
    }
    fn putExternalRansOrderZeroEncoding(&mut self, series: DataSeries) -> io::Result<()> {
        let codec = self.compressor(&CompressorDescriptor::withArg(
            Method::RANSNx16,
            RANSOrder::ZERO.ordinal(),
        ))?;
        self.putDefaultExternalEncoding(series, codec)
    }
    fn putExternalFQZCompEncoding(&mut self, series: DataSeries) -> io::Result<()> {
        let codec = self.compressor(&CompressorDescriptor::withArg(Method::FQZCOMP, 0))?;
        self.putDefaultExternalEncoding(series, codec)
    }
    fn putExternalRangeOrderOneEncoding(&mut self, series: DataSeries) -> io::Result<()> {
        let codec = self.compressor(&CompressorDescriptor::withArg(
            Method::ADAPTIVE_ARITHMETIC,
            RangeParams::ORDER_FLAG_MASK,
        ))?;
        self.putDefaultExternalEncoding(series, codec)
    }
    fn putExternalRangeOrderZeroEncoding(&mut self, series: DataSeries) -> io::Result<()> {
        let codec = self.compressor(&CompressorDescriptor::withArg(
            Method::ADAPTIVE_ARITHMETIC,
            0,
        ))?;
        self.putDefaultExternalEncoding(series, codec)
    }
}
