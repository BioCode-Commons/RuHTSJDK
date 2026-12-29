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
    DataSeries, DataSeriesType, EncodingDescriptor, EncodingID,
};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{
    cram::{
        compression::{
            CompressionPlan, ExternalCompressor, RAWExternalCompressor, TrialCompressor,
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
    util::{decode_utf8, Log},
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
            thrown::argument(
                ErrorKind::InvalidInput,
                "Encoding strategy must have a compressor map cannot be null.",
            )
        })?;
        let mut out = Self::empty();
        for (&series, descriptor) in map {
            let primary = out.compressor(descriptor)?;
            let trials = strategy
                .getTrialCandidatesMap()
                .and_then(|m| m.get(&series))
                .filter(|v| !v.is_empty());
            let codec: Compressor = if let Some(trials) = trials {
                let mut candidates = Vec::with_capacity(trials.len() + 1);
                candidates.push(primary);
                for desc in trials.iter() {
                    candidates.push(out.compressor(desc)?);
                }
                Rc::new(TrialCompressor::new(candidates)?)
            } else {
                primary
            };
            match series {
                DataSeries::RN_ReadName | DataSeries::IN_Insertion | DataSeries::SC_SoftClip => {
                    let delimiter = if series == DataSeries::RN_ReadName
                        && descriptor.method() == Method::NAME_TOKENISER
                    {
                        0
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
        Self::fromInputStreamWithWarning(input, Self::log)
    }
    pub(super) fn log(message: &str) {
        Log::getInstance("CompressionHeaderEncodingMap").warn([message]);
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
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("tagID {id} overlaps with data series content ID"),
            ));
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
    /// A map with the given encodings for a writer that leaves the compression to others. RAW
    /// stands for the compressors of the external blocks.
    pub(super) fn of_streams(
        entries: BTreeMap<DataSeries, EncodingDescriptor>,
        ids: &[i32],
    ) -> Self {
        let raw: Compressor = Rc::new(RAWExternalCompressor::new());
        let mut out = Self::empty();
        out.entries = Rc::new(RefCell::new(entries));
        out.compressors = Rc::new(RefCell::new(
            ids.iter().map(|&id| (id, raw.clone())).collect(),
        ));
        out
    }
    pub(super) fn series(&self) -> BTreeMap<DataSeries, EncodingDescriptor> {
        self.entries.borrow().clone()
    }
    // Equivalence: EQH-CRAM-POOL
    /// What a job computes for each external block, see `ExternalCompressor::plan`.
    pub(crate) fn plans(&self, ahead: i32) -> Option<BTreeMap<i32, CompressionPlan>> {
        let compressors = self.compressors.borrow();
        let plan = |(&id, codec): (&i32, &Compressor)| {
            let valid = id != Block::NO_CONTENT_ID;
            Some((id, codec.plan(ahead).filter(|_| valid)?))
        };
        compressors.iter().map(plan).collect()
    }
    // Equivalence: EQH-CRAM-POOL
    /// The block that `createCompressedBlockForStream` makes, from the results of a job.
    pub(crate) fn settle(
        &self,
        content_id: i32,
        plan: &CompressionPlan,
        raw_length: i32,
        results: Vec<Vec<u8>>,
    ) -> io::Result<Block> {
        if raw_length == 0 {
            return self.createCompressedBlockForStream(None, content_id, &[]);
        }
        let codec = self.compressors.borrow()[&content_id].clone();
        let (method, bytes) = codec.settle(plan, results)?;
        Block::createExternalBlock(method, content_id, bytes, raw_length)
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
        let codec=self.compressors.borrow().get(&content_id).cloned().ok_or_else(||thrown::null_pointer(ErrorKind::InvalidInput, "Cannot invoke \"htsjdk.samtools.cram.compression.ExternalCompressor.compress(byte[], htsjdk.samtools.cram.structure.CRAMCodecModelContext)\" because \"compressor\" is null"))?;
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
        self.createCompressedBlockForStream(context, content_id, writer.as_slice())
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
                return Err(thrown::overflow(ErrorKind::InvalidInput));
            }
            data.extend_from_slice(series.getCanonicalName().as_bytes());
            write_descriptor(&mut data, params)?;
            if data.len() > MAX {
                return Err(thrown::overflow(ErrorKind::InvalidInput));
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
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                "Attempt to use an external encoding as a core encoding",
            ));
        }
        self.entries.borrow_mut().insert(series, descriptor);
        self.compressors
            .borrow_mut()
            .remove(&series.getExternalBlockContentId());
        Ok(())
    }
    pub fn putExternalEncoding(
        &mut self,
        series: DataSeries,
        descriptor: EncodingDescriptor,
        codec: Compressor,
    ) -> io::Result<()> {
        if !descriptor.getEncodingID().isExternalEncoding() {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                "Attempt to use an external encoding as a core encoding",
            ));
        }
        self.entries.borrow_mut().insert(series, descriptor);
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

pub(super) fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, error)
}
pub(super) fn take<'a>(data: &mut &'a [u8], n: i32) -> io::Result<&'a [u8]> {
    let len = usize::try_from(n)
        .map_err(|_| thrown::negative_size(ErrorKind::InvalidInput, n.to_string()))?;
    let (part, rest) = data
        .split_at_checked(len)
        .ok_or_else(|| thrown::underflow(ErrorKind::UnexpectedEof))?;
    *data = rest;
    Ok(part)
}
pub(super) fn read_descriptor(data: &mut &[u8]) -> io::Result<EncodingDescriptor> {
    let code = take(data, 1)?[0] as i8;
    let values = EncodingID::values();
    let id = *values.get(code as usize).ok_or_else(|| {
        thrown::array_index(
            ErrorKind::InvalidInput,
            format!("Index {code} out of bounds for length {}", values.len()),
        )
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
    let n = usize::try_from(n)
        .map_err(|_| thrown::negative_size(ErrorKind::InvalidInput, n.to_string()))?;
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
