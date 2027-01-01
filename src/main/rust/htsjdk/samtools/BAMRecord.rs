/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Lazily decoded BAM alignment. The offsets below always refer to the original
//! wire layout, even after a field has been replaced with a different size.
//! Accessors that decode a field require a mutable borrow. Use asSAMRecord for
//! the full SAM API or eagerDecode to release the backing byte buffer.
#![allow(non_snake_case)]

use super::{
    sam_record::TagProof,
    util::{BinaryCodec, StringUtil},
    BinaryCigarCodec, BinaryTagCodec, Cigar, CigarOperator, SAMAttributeError, SAMAttributeKey,
    SAMBinaryTagAndValue, SAMFileHeader, SAMRecord, SAMRecordError, SAMTag, SAMTagAndValue,
    SAMTagCodecError, SAMTagValue, ValidationStringency,
};
use std::{fmt, io, sync::Arc};

#[derive(Debug)]
pub enum BAMRecordError {
    Record(SAMRecordError),
    Tag(SAMTagCodecError),
    Io(io::Error),
    Runtime(String),
    StringIndex(String),
    NegativeArraySize(i32),
}

impl BAMRecordError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Record(e) => e.className(),
            Self::Tag(e) => e.className(),
            Self::Io(e) => {
                if let Some(class) = BinaryCodec::read_exception_class(e) {
                    return class;
                }
                match e.kind() {
                    io::ErrorKind::InvalidInput => "java.lang.IllegalArgumentException",
                    io::ErrorKind::Unsupported => "java.lang.IllegalStateException",
                    io::ErrorKind::UnexpectedEof => "htsjdk.samtools.util.RuntimeEOFException",
                    _ => "htsjdk.samtools.util.RuntimeIOException",
                }
            }
            Self::Runtime(_) => "java.lang.RuntimeException",
            Self::StringIndex(_) => "java.lang.StringIndexOutOfBoundsException",
            Self::NegativeArraySize(_) => "java.lang.NegativeArraySizeException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Record(e) => e.getMessageOrNull().map(str::to_owned),
            Self::Tag(e) => e.getMessage(),
            Self::Io(e) => Some(
                super::util::BlockGunzipper::intel_error_message(e)
                    .map_or_else(|| e.to_string(), str::to_owned),
            ),
            Self::Runtime(s) | Self::StringIndex(s) => Some(s.clone()),
            Self::NegativeArraySize(n) => Some(n.to_string()),
        }
    }
}
impl fmt::Display for BAMRecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Record(e) => fmt::Display::fmt(e, f),
            Self::Tag(e) => fmt::Display::fmt(e, f),
            Self::Io(e) => fmt::Display::fmt(e, f),
            Self::Runtime(s) | Self::StringIndex(s) => f.write_str(s),
            Self::NegativeArraySize(n) => write!(f, "{n}"),
        }
    }
}
impl std::error::Error for BAMRecordError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Record(e) => Some(e),
            Self::Tag(e) => Some(e),
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}
impl From<SAMRecordError> for BAMRecordError {
    fn from(e: SAMRecordError) -> Self {
        Self::Record(e)
    }
}
impl From<SAMTagCodecError> for BAMRecordError {
    fn from(e: SAMTagCodecError) -> Self {
        Self::Tag(e)
    }
}
impl From<SAMAttributeError> for BAMRecordError {
    fn from(e: SAMAttributeError) -> Self {
        Self::Record(e.into())
    }
}
impl From<io::Error> for BAMRecordError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
type Result<T> = std::result::Result<T, BAMRecordError>;

#[derive(Clone, Debug)]
pub struct BAMRecord {
    record: SAMRecord,
    original: Option<Vec<u8>>,
    name_size: i16,
    cigar_count: i32,
    read_length: i32,
    name_length_valid: bool,
    cigar_length_valid: bool,
    read_length_valid: bool,
    cigar_decoded: bool,
    attributes_decoded: bool,
    tag_proof: Option<TagProof>,
    stale: bool,
}

macro_rules! fixed {
    ($($get:ident, $set:ident, $ty:ty);+ $(;)?)=>{
        $(
        pub fn $get(&self)->$ty { self.record.$get() }
        pub fn $set(&mut self,v:$ty){ self.record.$set(v); }
        )+
    };
}

impl BAMRecord {
    pub const CIGAR_SIZE_MULTIPLIER: i16 = 4;
    pub const MAX_CIGAR_OPERATORS: i32 = 0xffff;
    pub const MAX_CIGAR_ELEMENT_LENGTH: i32 = (1 << 28) - 1;
    pub(super) const BASES: &[u8; 16] = b"=ACMGRSVTWYHKDBN";

    /// The bin from the input is not authoritative. HTSJDK recomputes it on
    /// output from the current alignment and reference length.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        header: impl Into<Option<Arc<SAMFileHeader>>>,
        referenceID: i32,
        coordinate: i32,
        readNameLength: i16,
        mappingQuality: i16,
        _indexingBin: i32,
        cigarLen: i32,
        flags: i32,
        readLen: i32,
        mateReferenceID: i32,
        mateCoordinate: i32,
        insertSize: i32,
        restOfData: Vec<u8>,
    ) -> Result<Self> {
        let mut record = SAMRecord::for_bam(header.into(), referenceID, mateReferenceID)?;
        record.setAlignmentStart(coordinate);
        record.setMappingQuality(i32::from(mappingQuality));
        record.setFlags(flags);
        record.setMateAlignmentStart(mateCoordinate);
        record.setInferredInsertSize(insertSize);
        Ok(Self {
            record,
            original: Some(restOfData),
            name_size: readNameLength,
            cigar_count: cigarLen,
            read_length: readLen,
            name_length_valid: true,
            cigar_length_valid: true,
            read_length_valid: true,
            cigar_decoded: false,
            attributes_decoded: false,
            tag_proof: None,
            stale: false,
        })
    }

    fixed! {
        getAlignmentStart,setAlignmentStart,i32;
        getFlags,setFlags,i32;
        getMappingQuality,setMappingQuality,i32;
        getMateAlignmentStart,setMateAlignmentStart,i32;
        getInferredInsertSize,setInferredInsertSize,i32;
        getValidationStringency,setValidationStringency,ValidationStringency;
        getReadPairedFlag,setReadPairedFlag,bool;
        getReadUnmappedFlag,setReadUnmappedFlag,bool;
        getReadNegativeStrandFlag,setReadNegativeStrandFlag,bool;
        getDuplicateReadFlag,setDuplicateReadFlag,bool;
    }

    pub fn getReferenceName(&self) -> &str {
        self.record.getReferenceName()
    }
    pub fn getMateReferenceName(&self) -> &str {
        self.record.getMateReferenceName()
    }
    pub fn getReferenceIndex(&self) -> Result<i32> {
        Ok(self.record.getReferenceIndex()?)
    }
    pub fn getMateReferenceIndex(&self) -> Result<i32> {
        Ok(self.record.getMateReferenceIndex()?)
    }
    pub fn setReferenceIndex(&mut self, index: i32) -> Result<()> {
        Ok(self.record.setReferenceIndex(index)?)
    }
    pub fn setMateReferenceIndex(&mut self, index: i32) -> Result<()> {
        Ok(self.record.setMateReferenceIndex(index)?)
    }
    pub fn setReferenceName<'a>(&mut self, name: impl Into<Option<&'a str>>) -> Result<()> {
        Ok(self.record.setReferenceName(name)?)
    }
    pub fn setMateReferenceName<'a>(&mut self, name: impl Into<Option<&'a str>>) -> Result<()> {
        Ok(self.record.setMateReferenceName(name)?)
    }
    pub fn getHeader(&self) -> Option<&SAMFileHeader> {
        self.record.getHeader()
    }
    pub fn setHeader(&mut self, header: impl Into<Option<Arc<SAMFileHeader>>>) -> Result<()> {
        Ok(self.record.setHeader(header)?)
    }

    /// Reader metadata is independent of the undecoded variable-length block.
    pub(super) fn setFileSource(&mut self, source: Arc<super::SAMFileSource>) {
        self.record.setFileSource(source);
    }

    pub fn getVariableBinaryRepresentation(&self) -> Option<&[u8]> {
        if self.stale {
            None
        } else {
            self.original.as_deref()
        }
    }
    pub fn getAttributesBinarySize(&self) -> i32 {
        self.getVariableBinaryRepresentation()
            .map_or(-1, |v| (v.len() as i32).wrapping_sub(self.tagOffset()))
    }
    fn basesOffset(&self) -> i32 {
        i32::from(self.name_size).wrapping_add(
            self.cigar_count
                .wrapping_mul(i32::from(Self::CIGAR_SIZE_MULTIPLIER)),
        )
    }
    fn qualsOffset(&self) -> i32 {
        self.basesOffset()
            .wrapping_add(self.read_length.wrapping_add(1) / 2)
    }
    fn tagOffset(&self) -> i32 {
        self.qualsOffset().wrapping_add(self.read_length)
    }

    pub fn getReadNameLength(&self) -> Result<i32> {
        if self.name_length_valid {
            Ok(i32::from(self.name_size) - 1)
        } else {
            Ok(self.record.getReadNameLength()?)
        }
    }
    pub fn getReadName(&mut self) -> Result<Option<&str>> {
        if self.record.getReadName().is_none() {
            if let Some(data) = &self.original {
                let n = i32::from(self.name_size) - 1;
                let bytes = data.get(..n as usize).ok_or_else(|| {
                    BAMRecordError::StringIndex(format!(
                        "offset 0, count {n}, length {}",
                        data.len()
                    ))
                })?;
                if let Some(s) = std::str::from_utf8(bytes).ok().filter(|s| s.is_ascii()) {
                    self.record.setReadName(s);
                } else {
                    self.record
                        .setReadName(StringUtil::bytesToString(bytes).as_str());
                }
            }
        }
        Ok(self.record.getReadName())
    }
    pub fn setReadName<'a>(&mut self, name: impl Into<Option<&'a str>>) {
        self.record.setReadName(name);
        self.name_length_valid = false;
        self.stale = true;
    }
    pub fn getReadLength(&self) -> i32 {
        if self.read_length_valid
            || (self.record.getReadBases().is_none() && self.original.is_some())
        {
            self.read_length
        } else {
            self.record.getReadLength()
        }
    }
    pub fn getReadBases(&mut self) -> Result<Option<&[u8]>> {
        if self.record.getReadBases().is_none() {
            if let Some(data) = &self.original {
                let n = usize::try_from(self.read_length)
                    .map_err(|_| BAMRecordError::NegativeArraySize(self.read_length))?;
                let bases = if n == 0 {
                    Vec::new()
                } else {
                    let offset = self.basesOffset() as usize;
                    let bytes = data
                        .get(offset..)
                        .and_then(|d| d.get(..n.div_ceil(2)))
                        .ok_or_else(|| {
                            let bad = offset.max(data.len());
                            SAMRecordError::Index(format!(
                                "Index {bad} out of bounds for length {}",
                                data.len()
                            ))
                        })?;
                    super::SAMUtils::unpackBases(bytes, n)
                };
                self.record.setReadBases(bases);
            }
        }
        Ok(self.record.getReadBases())
    }
    pub fn setReadBases(&mut self, value: impl Into<Option<Vec<u8>>>) {
        self.record.setReadBases(value);
        self.stale = true;
        self.read_length_valid = false;
    }
    pub fn getReadString(&mut self) -> Result<String> {
        self.getReadBases()?;
        Ok(self.record.getReadString()?)
    }
    pub fn setReadString<'a>(&mut self, value: impl Into<Option<&'a str>>) {
        let value = value.into();
        self.record.setReadString(value);
        // SAMRecord writes the '*' sentinel directly, bypassing setReadBases.
        if value != Some(SAMRecord::NULL_SEQUENCE_STRING) {
            self.stale = true;
            self.read_length_valid = false;
        }
    }
    pub fn getBaseQualities(&mut self) -> Result<Option<&[u8]>> {
        if self.record.getBaseQualities().is_none() {
            if let Some(data) = &self.original {
                let n = usize::try_from(self.read_length)
                    .map_err(|_| BAMRecordError::NegativeArraySize(self.read_length))?;
                let qualities = if n == 0 {
                    Vec::new()
                } else {
                    let offset = self.qualsOffset();
                    let bytes = data
                        .get(offset as usize..)
                        .and_then(|d| d.get(..n))
                        .ok_or_else(|| {
                            SAMRecordError::Index(format!(
                                "arraycopy: last source index {} out of bounds for byte[{}]",
                                self.tagOffset(),
                                data.len()
                            ))
                        })?;
                    if bytes[0] == 0xff {
                        Vec::new()
                    } else {
                        bytes.to_vec()
                    }
                };
                self.record.setBaseQualities(qualities);
            }
        }
        Ok(self.record.getBaseQualities())
    }
    pub fn setBaseQualities(&mut self, value: impl Into<Option<Vec<u8>>>) {
        self.record.setBaseQualities(value);
        self.stale = true;
    }
    pub fn getBaseQualityString(&mut self) -> Result<Option<String>> {
        self.getBaseQualities()?;
        Ok(self.record.getBaseQualityString()?)
    }
    pub fn setBaseQualityString<'a>(&mut self, value: impl Into<Option<&'a str>>) -> Result<()> {
        self.record.setBaseQualityString(value)?;
        self.stale = true;
        Ok(())
    }
    pub fn setCigar(&mut self, cigar: impl Into<Option<Cigar>>) {
        self.record.setCigar(cigar);
        self.cigar_decoded = true;
        self.cigar_length_valid = false;
        self.stale = true;
    }
    pub fn setCigarString<'a>(&mut self, text: impl Into<Option<&'a str>>) {
        self.record.setCigarString(text);
        self.cigar_decoded = true;
        self.cigar_length_valid = false;
        self.stale = true;
    }
    pub fn getCigarLength(&self) -> Result<i32> {
        if self.cigar_length_valid {
            Ok(self.cigar_count)
        } else {
            Ok(self.record.getCigarLength()?)
        }
    }
    pub fn isSentinelCigar(cigar: &Cigar, readLength: i32) -> bool {
        matches!(cigar.getCigarElements(),[soft,skip] if
            soft.getOperator()==CigarOperator::S && skip.getOperator()==CigarOperator::N &&
            (soft.getLength()==readLength || readLength==0))
    }
    fn extractCigarFromCGAttribute(&mut self) -> Result<()> {
        self.decodeAttributes()?;
        let Some(tag) = self.record.getAttribute(SAMTag::CG)? else {
            return Ok(());
        };
        let decoded = Self::decodeCG(self.record.getCigar()?, tag)?;
        // The logical CIGAR changes, but the original count still describes
        // the two words on disk. Only an explicit setter resets that count.
        self.record.setCigar(decoded);
        self.setAttribute(SAMTag::CG, None)
    }
    pub(super) fn decodeCG(
        sentinel: &Cigar,
        tag: &SAMTagValue,
    ) -> std::result::Result<Cigar, SAMRecordError> {
        let SAMTagValue::IntArray(words) = tag else {
            let name = tag.className();
            return Err(SAMRecordError::ClassCast(format!("class {name} cannot be cast to class [I ({name} and [I are in module java.base of loader 'bootstrap')")));
        };
        let decoded = words
            .read(BinaryCigarCodec::decode)
            .map_err(SAMRecordError::IllegalArgument)?;
        if decoded.numCigarElements() <= Self::MAX_CIGAR_OPERATORS {
            return Err(SAMRecordError::IllegalState(format!(
                "Only Cigar with > {} operators should be placed in CG tag. Found {} operators. \n Here's the Cigar:\n{}",
                Self::MAX_CIGAR_OPERATORS,decoded.numCigarElements(),decoded.toString())));
        }
        for (what, expected, actual) in [
            (
                "reference",
                sentinel.getReferenceLength(),
                decoded.getReferenceLength(),
            ),
            ("read", sentinel.getReadLength(), decoded.getReadLength()),
        ] {
            if actual != expected {
                return Err(SAMRecordError::IllegalState(format!("Sentinel cigar and CG cigar should have the same {what} length. Found {expected} and {actual}.\n Here's the Cigar:\n{}",decoded.toString())));
            }
        }
        Ok(decoded)
    }

    fn decodeCigar(&mut self) -> Result<()> {
        if self.cigar_decoded {
            return Ok(());
        }
        if let Some(data) = &self.original {
            let bytes = data
                .get(self.name_size as usize..self.basesOffset() as usize)
                .ok_or(SAMTagCodecError::IndexOutOfBounds)?;
            let cigar =
                BinaryCigarCodec::decodeBytes(bytes).map_err(SAMRecordError::IllegalArgument)?;
            let sentinel = Self::isSentinelCigar(&cigar, self.getReadLength());
            self.record.setCigar(cigar);
            // Set the flag before inspecting CG. Either the tag or the CIGAR
            // can be the first field the caller requests.
            self.cigar_decoded = true;
            if sentinel {
                self.extractCigarFromCGAttribute()?;
            }
            if self.getHeader().is_some()
                && self.getValidationStringency() != ValidationStringency::SILENT
                && !self.getReadUnmappedFlag()
            {
                self.getReadName()?;
                if let Some(errors) = self.record.validateCigar(-1)? {
                    for error in errors {
                        if self.getValidationStringency() == ValidationStringency::STRICT {
                            return Err(SAMRecordError::Format(format!(
                                "SAM validation error: {error}"
                            ))
                            .into());
                        }
                        eprintln!("Ignoring SAM validation error: {error}");
                    }
                }
            }
        }
        Ok(())
    }
    pub fn getCigar(&mut self) -> Result<&Cigar> {
        self.decodeCigar()?;
        Ok(self.record.getCigar()?)
    }
    pub fn getCigarOrNull(&mut self) -> Result<Option<&Cigar>> {
        self.decodeCigar()?;
        Ok(self.record.getCigarOrNull()?)
    }
    pub fn getCigarString(&mut self) -> Result<Option<&str>> {
        self.decodeCigar()?;
        Ok(self.record.getCigarString())
    }
    pub fn getAlignmentEnd(&mut self) -> Result<i32> {
        if !self.getReadUnmappedFlag() {
            self.decodeCigar()?;
        }
        Ok(self.record.getAlignmentEnd()?)
    }
    pub fn computeIndexingBin(&mut self) -> Result<i32> {
        if !self.getReadUnmappedFlag() {
            self.decodeCigar()?;
        }
        Ok(self.record.computeIndexingBin()?)
    }
    fn decodeAttributes(&mut self) -> Result<()> {
        if self.attributes_decoded {
            return Ok(());
        }
        self.attributes_decoded = true;
        if let Some(data) = &self.original {
            let offset = self.tagOffset();
            let length = (data.len() as i32).wrapping_sub(offset);
            let attributes =
                BinaryTagCodec::readTags(data, offset, length, self.getValidationStringency())?;
            self.record.setAttributes(attributes);
            if self.record.hasAttribute(SAMTag::CG)? {
                self.getCigarOrNull()?;
            }
        }
        Ok(())
    }
    pub fn getBinaryAttributes(&mut self) -> Result<Option<&SAMBinaryTagAndValue>> {
        self.decodeAttributes()?;
        Ok(self.record.getBinaryAttributes())
    }
    pub fn getAttributes(&mut self) -> Result<Vec<SAMTagAndValue>> {
        self.decodeAttributes()?;
        Ok(self.record.getAttributes()?)
    }
    pub fn getAttribute(&mut self, key: impl SAMAttributeKey) -> Result<Option<&SAMTagValue>> {
        // Java resolves the key before dispatching to the lazy BAM getter.
        let tag = key.binaryTag()?;
        self.decodeAttributes()?;
        Ok(self.record.getAttribute(tag)?)
    }
    pub fn hasAttribute(&mut self, key: impl SAMAttributeKey) -> Result<bool> {
        Ok(self.getAttribute(key)?.is_some())
    }
    pub fn setAttribute(
        &mut self,
        key: impl SAMAttributeKey,
        value: impl Into<Option<SAMTagValue>>,
    ) -> Result<()> {
        self.setAttributeWithSign(key, value.into(), false)
    }
    pub fn setAttributeWithSign(
        &mut self,
        key: impl SAMAttributeKey,
        value: Option<SAMTagValue>,
        unsigned: bool,
    ) -> Result<()> {
        let tag = key.binaryTag()?;
        self.decodeAttributes()?;
        self.record.setAttributeWithSign(tag, value, unsigned)?;
        self.stale = true;
        Ok(())
    }
    pub fn setUnsignedArrayAttribute(
        &mut self,
        key: impl SAMAttributeKey,
        value: impl Into<SAMTagValue>,
    ) -> Result<()> {
        // SAMRecord checks the array shape before resolving the key.
        let value = value.into();
        if !matches!(
            &value,
            SAMTagValue::ByteArray(_)
                | SAMTagValue::ShortArray(_)
                | SAMTagValue::IntArray(_)
                | SAMTagValue::FloatArray(_)
        ) {
            return Err(SAMAttributeError::IllegalArgument(format!(
                "Non-array passed to setUnsignedArrayAttribute for tag {}",
                key.tagName()?
            ))
            .into());
        }
        self.setAttributeWithSign(key, Some(value), true)
    }
    pub fn clearAttributes(&mut self) -> Result<()> {
        if !self.attributes_decoded {
            self.getCigarOrNull()?;
        }
        self.attributes_decoded = true;
        self.stale = true;
        self.record.clearAttributes();
        Ok(())
    }
    fn decodeAll(&mut self) -> Result<()> {
        self.getReadName()?;
        self.getCigarOrNull()?;
        self.getReadBases()?;
        self.getBaseQualities()?;
        self.decodeAttributes()
    }
    // An eager query must report malformed records before filtering. Read the
    // name and CIGAR normally, including the long-CIGAR hook. Only plain,
    // complete frames can postpone allocating bases, qualities and tags.
    pub(super) fn canDeferEagerFields(&mut self) -> Result<bool> {
        self.can_defer_fields(false)
    }

    pub(super) fn can_defer_fields(&mut self, arrays: bool) -> Result<bool> {
        self.can_defer_spill_fields(arrays, false)
    }

    pub(super) fn can_defer_spill_fields(&mut self, arrays: bool, opaque_tags: bool) -> Result<bool> {
        self.defer_checked::<false>(arrays, opaque_tags)
    }

    pub(super) fn can_defer_read_end_fields(&mut self) -> Result<bool> {
        self.defer_checked::<true>(true, false)
    }

    fn defer_checked<const READ_END: bool>(&mut self, arrays: bool, opaque_tags: bool) -> Result<bool> {
        if self.cigar_decoded {
            return Ok(false);
        }
        self.check_payload::<READ_END>(arrays, opaque_tags)
    }

    // An indexed BAM copy has already decoded the CIGAR. Reuse the same
    // structural checks as the spill reader before skipping field allocation.
    pub(super) fn index_fields_for_copy(&mut self) -> Result<&SAMRecord> {
        if !self.check_payload::<false>(true, false)? {
            self.decodeAll()?;
        }
        Ok(&self.record)
    }

    fn check_payload<const READ_END: bool>(&mut self, arrays: bool, opaque_tags: bool) -> Result<bool> {
        if self.stale || self.attributes_decoded || self.read_length < 0 {
            return Ok(false);
        }
        self.getReadName()?;
        self.getCigarOrNull()?;
        if self.attributes_decoded {
            return Ok(false);
        }
        let Some(data) = self.getVariableBinaryRepresentation() else {
            return Ok(false);
        };
        // A decoded CIGAR guarantees that basesOffset is in bounds. Compute
        // the remaining length without Java's signed offset wraparound.
        let n = i64::from(self.read_length);
        let end = i64::from(self.basesOffset()) + (n + 1) / 2 + n;
        if data.len() > i32::MAX as usize || end > data.len() as i64 {
            return Ok(false);
        }
        // Only this opt-in, unfiltered iterator needs the group. A successful
        // full walk already checked every field accepted by complete_tags.
        // Leave other cases to the ordinary eager reader and its diagnostics.
        if READ_END && self.tag_proof.is_none() && end == i64::from(self.tagOffset()) {
            let bytes = &data[end as usize..];
            if bytes.len() > 256 {
                if let Some(group) = Self::checked_read_end_group(bytes, self.read_length) {
                    self.tag_proof = Some(group);
                    return Ok(true);
                }
            }
        }
        // A private BAM writer preserves the original tag block. A query
        // comparison may still need to consult HI and report a decoding error.
        Ok(opaque_tags || BinaryTagCodec::complete_tags(&data[end as usize..], arrays))
    }
    pub fn eagerDecode(&mut self) -> Result<()> {
        self.decodeAll()?;
        self.record.eagerDecode()?;
        self.original = None;
        Ok(())
    }
    pub fn getSAMString(&mut self) -> Result<String> {
        Ok(self.asSAMRecord()?.getSAMString()?)
    }
    /// Materialize all fields without invalidating the reusable BAM payload.
    pub fn asSAMRecord(&mut self) -> Result<&SAMRecord> {
        self.decodeAll()?;
        Ok(&self.record)
    }
    /// A mutable SAM view allows changes of arbitrary size, so no cached
    /// lengths or original bytes can be reused after returning this view.
    pub fn asSAMRecordMut(&mut self) -> Result<&mut SAMRecord> {
        self.decodeAll()?;
        self.stale = true;
        self.name_length_valid = false;
        self.read_length_valid = false;
        self.cigar_length_valid = false;
        self.original = None;
        Ok(&mut self.record)
    }
    pub fn intoSAMRecord(mut self) -> Result<SAMRecord> {
        self.decodeAll()?;
        Ok(self.intoRetainedRecord())
    }

    // A full predecessor in the opt-in BAM read-end stream may contain
    // long strings and arrays. Do not decode or replace its attributes.
    // Record a location only after checking every key, boundary and value.
    pub(super) fn remember_read_end_group(&mut self) {
        if self.attributes_decoded || self.tag_proof.is_some() || self.getAttributesBinarySize() <= 256 {
            return;
        }
        let Some(data) = self.getVariableBinaryRepresentation() else {
            return;
        };
        let Ok(start) = usize::try_from(self.tagOffset()) else {
            return;
        };
        let Some(bytes) = data.get(start..) else {
            return;
        };
        self.tag_proof = Self::checked_read_end_group(bytes, self.read_length);
    }

    fn checked_read_end_group(bytes: &[u8], read_length: i32) -> Option<TagProof> {
        let width = usize::try_from(read_length).ok()?;
        let mut group = None;
        let mut program = false;
        BinaryTagCodec::scan_ascii_tags::<false>(bytes, width, |key, value, offset| {
            match key.to_le_bytes() {
                [b'P', b'G'] => {
                    value?;
                    program = true;
                }
                [b'R', b'G'] => {
                    value?;
                    group = Some(u16::try_from(offset).ok()?.to_le_bytes());
                }
                _ => {}
            }
            Some(())
        })?;
        group.map(|offset| {
            if program {
                TagProof::ReadEndPair
            } else {
                TagProof::ReadEndGroup(offset)
            }
        })
    }

    /// Transfer the frame without forcing fields that a coordinate-only
    /// filter does not need. Strict validation and eager reads happen earlier.
    #[inline]
    pub(super) fn intoReaderRecord(self) -> Result<SAMRecord> {
        let offset = (!self.attributes_decoded).then(|| self.tagOffset());
        let tag_proof = if self.stale { None } else { self.tag_proof };
        let mut record = self.intoRetainedRecord();
        if let Some(offset) = offset {
            record.deferBAMAttributes(offset, tag_proof);
        }
        Ok(record)
    }
    #[inline]
    fn intoRetainedRecord(mut self) -> SAMRecord {
        // Materializing fields does not imply eagerDecode or a setter.
        // Preserve byte-for-byte tag order and integer widths for writers.
        let attributes_size = self.getAttributesBinarySize();
        // Even a stale block can supply null fields through a later getter.
        // Keep its original offsets independently of cached length validity.
        let bases_offset = self.basesOffset();
        self.record.retainBAM(
            self.original,
            attributes_size,
            self.name_size,
            bases_offset,
            self.read_length,
            self.read_length_valid,
            self.name_length_valid,
            self.stale,
        );
        if self.cigar_length_valid {
            self.record.retainCigarCount(self.cigar_count);
        }
        self.record
    }
    // Only after validPackedGroup and only for a final, unfiltered pass.
    // M ((I | D) M)+ with positive lengths has no clips, adjacent indels
    // or CG sentinel. The last M ends at the maximum reference position.
    // Leave all other CIGARs to the original decoder and error handling.
    fn checkAlternatingMatches(&self) -> Option<()> {
        if !self.cigar_length_valid
            || !self.name_length_valid
            || !self.read_length_valid
            || self.getValidationStringency() != ValidationStringency::STRICT
            || self.getReadUnmappedFlag()
            || self.cigar_count % 2 != 1
            || !(1..i32::MAX).contains(&self.read_length)
        {
            return None;
        }
        let data = self.getVariableBinaryRepresentation()?;
        let n = usize::try_from(self.name_size).ok()?;
        let name = data.get(..n)?.strip_suffix(&[0])?;
        if name.is_empty() || !name.is_ascii() || name.contains(&0) {
            return None;
        }
        let end = usize::try_from(self.basesOffset()).ok()?;
        let (words, _) = data.get(n..end)?.as_chunks::<4>();
        let start = self.record.getAlignmentStart();
        let (mut read, mut pos) = (0i32, start);
        for (i, &bytes) in words.iter().enumerate() {
            let op = u32::from_le_bytes(bytes);
            let len = (op >> 4) as i32;
            if len == 0 {
                return None;
            }
            match (i % 2, op & 15) {
                (0, 0) => {
                    read = read.checked_add(len)?;
                    pos = pos.checked_add(len)?;
                }
                (1, 1) => read = read.checked_add(len)?,
                (1, 2) => pos = pos.checked_add(len)?,
                _ => return None,
            }
        }
        let sequence = self.getHeader()?.getSequenceByIndex(self.getReferenceIndex().ok()?)?;
        (read == self.read_length && start > 0 && pos - 1 <= sequence.getSequenceLength())
            .then_some(())
    }

    /// Borrow a fresh frame only until its one consumer finishes the line.
    /// Positive M cannot refer to CG. Decoded tags still use their getters.
    pub(super) fn pending_text_frame(&self) -> Option<(usize, usize, &[u8])> {
        if self.cigar_count != 1
            || !self.cigar_length_valid
            || !self.name_length_valid
            || !self.read_length_valid
            || self.attributes_decoded
            || self.getReadUnmappedFlag()
            || !(1..=256).contains(&self.read_length)
        {
            return None;
        }
        let n = usize::try_from(self.name_size).ok()?;
        let bytes = self.getVariableBinaryRepresentation()?;
        let word = bytes.get(n..n + 4)?;
        (word == ((self.read_length as u32) << 4).to_le_bytes())
            .then_some((n, self.read_length as usize, bytes))
    }
    pub(super) fn encodingFields(&self) -> &SAMRecord {
        &self.record
    }
    pub(super) fn decodedForEncoding(&mut self) -> Result<&mut SAMRecord> {
        self.decodeAll()?;
        Ok(&mut self.record)
    }
}

impl super::sam_record::ValidationInput for BAMRecord {
    type Error = BAMRecordError;

    fn fields(&self) -> &SAMRecord {
        &self.record
    }
    fn diagnosticReadName(&mut self) -> Result<Option<&str>> {
        self.getReadName()
    }
    fn cigarLength(&self) -> Result<i32> {
        self.getCigarLength()
    }
    fn loadAttributes(&mut self) -> Result<()> {
        self.decodeAttributes()
    }
    fn validPackedGroup(&mut self, final_tags: bool) -> bool {
        self.tag_proof = None;
        if self.stale
            || self.attributes_decoded
            || self.cigar_decoded
            || self.name_size <= 0
            || self.cigar_count < 0
            || self.read_length < 0
        {
            return false;
        }
        let Some(data) = &self.original else {
            return false;
        };
        let n = i64::from(self.read_length);
        let offset = i64::from(self.name_size) + 4 * i64::from(self.cigar_count) + (n + 1) / 2 + n;
        if data.len() > i32::MAX as usize || offset > data.len() as i64 {
            return false;
        }
        // Only the final private iterator may leave arrays pending. Its proof
        // is only for that exact byte slice and cannot answer scalar queries.
        if final_tags {
            let bytes = &data[offset as usize..];
            if bytes.len() > 256 {
                let mut group = None;
                let mut proof = TagProof::PrintableTable;
                let mut run = 0;
                let mut first = 0;
                let width = self.read_length as usize;
                let complete = BinaryTagCodec::scan_ascii_tags::<false>(bytes, width, |key, text, start| {
                    // Track adjacent same-width text while visiting every
                    // tag for validation. No specific tag name is assumed.
                    if text.is_some_and(|s| s.len() == width) {
                        if run == 0 {
                            first = start;
                        }
                        run += 1;
                        if run == 4 {
                            if let Ok(offset) = u16::try_from(first) {
                                proof = TagProof::SequenceRun(offset.to_le_bytes());
                            }
                        }
                    } else {
                        run = 0;
                    }
                    if key == i16::from_le_bytes(*b"RG") {
                        group = Some(std::str::from_utf8(text?).ok()?);
                    }
                    Some(())
                });
                let valid = complete.is_some()
                    && group.is_none_or(|id| self.getHeader().is_some_and(|h| h.getReadGroup(id).is_some()));
                if valid {
                    self.tag_proof = Some(proof);
                }
                return valid;
            }
        }
        // scalar_ids consumes the *entire* payload. Arrays, CG, duplicate
        // keys, malformed tails, non-string RG or unknown group IDs return
        // to readTags, preserving its exceptions and replacement order.
        let checked = match BinaryTagCodec::scalar_ids(&data[offset as usize..]) {
            Some((None, _)) => Some(false),
            Some((Some(rg), _))
                if self
                    .getHeader()
                    .is_some_and(|h| h.getReadGroup(rg).is_some()) =>
            {
                Some(true)
            }
            _ => None,
        };
        if !final_tags {
            self.tag_proof = checked.map(TagProof::ScalarGroup);
        }
        checked.is_some()
    }
    fn checkedMatchLengths(&mut self, final_tags: bool) -> Option<(i32, i32)> {
        if final_tags && self.cigar_count > 1 {
            self.checkAlternatingMatches()?;
            return Some((self.checkedQualityLength()?, self.read_length));
        }
        // The only alignment block of a single positive M must fit on
        // the reference. This excludes the CG sentinel and every CIGAR
        // validation error. Keep the decoded word for interval matching.
        if self.cigar_count != 1
            || self.getReadUnmappedFlag()
            || !(1..=Self::MAX_CIGAR_ELEMENT_LENGTH).contains(&self.read_length)
        {
            return None;
        }
        let data = self.getVariableBinaryRepresentation()?;
        let n = usize::try_from(self.name_size).ok()?;
        let name = data.get(..n)?.strip_suffix(&[0])?;
        let bytes = data.get(n..n + 4)?;
        if name.is_empty()
            || !name.is_ascii()
            || name.contains(&0)
            || bytes != ((self.read_length as u32) << 4).to_le_bytes()
        {
            return None;
        }
        let start = self.record.getAlignmentStart();
        let end = start.checked_add(self.read_length - 1)?;
        let sequence = self
            .getHeader()?
            .getSequenceByIndex(self.getReferenceIndex().ok()?)?;
        if start <= 0 || end > sequence.getSequenceLength() {
            return None;
        }
        // Match getBaseQualities' 0xff sentinel. Retaining the checked
        // frame allows both the name and quality bytes to stay lazy.
        let length = self.read_length as usize;
        let first = data
            .get(n + 4 + length.div_ceil(2)..)?
            .get(..length)?
            .first()?;
        let qualities = if *first == 0xff { 0 } else { self.read_length };
        let cigar = BinaryCigarCodec::decodeBytes(bytes).ok()?;
        self.record.setCigar(cigar);
        self.cigar_decoded = true;
        Some((qualities, self.read_length))
    }
    fn checkedQualityLength(&self) -> Option<i32> {
        // validPackedGroup checked all offsets, the tag table and the
        // absence of CG. Only the first quality byte distinguishes missing
        // qualities from a complete array. Do not touch the CIGAR here.
        if !self.read_length_valid || self.record.getBaseQualities().is_some() {
            return None;
        }
        let data = self.getVariableBinaryRepresentation()?;
        let start = usize::try_from(self.qualsOffset()).ok()?;
        let n = usize::try_from(self.read_length).ok()?;
        let first = data.get(start..)?.get(..n)?.first()?;
        Some(if *first == 0xff { 0 } else { self.read_length })
    }
    fn readLength(&self) -> i32 {
        self.getReadLength()
    }
    fn qualities(&mut self) -> Result<Option<&[u8]>> {
        self.getBaseQualities()
    }
    fn cigarReadLength(&mut self) -> Result<i32> {
        Ok(self.getCigar()?.getReadLength())
    }
}
