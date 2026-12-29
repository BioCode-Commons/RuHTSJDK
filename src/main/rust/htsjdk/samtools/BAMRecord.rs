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
    binary_tag_codec::ScalarTags,
    util::{BinaryCodec, StringUtil},
    BinaryCigarCodec, BinaryTagCodec, Cigar, CigarElement, CigarOperator, SAMAttributeError,
    SAMAttributeKey, SAMBinaryTagAndValue, SAMFileHeader, SAMRecord, SAMRecordError, SAMTag,
    SAMTagAndValue, SAMTagCodecError, SAMTagValue, ValidationStringency,
};
use std::{borrow::Cow, fmt, io, sync::Arc};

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
                    io::ErrorKind::UnexpectedEof if e.get_ref().is_none() => {
                        "htsjdk.samtools.util.RuntimeEOFException"
                    }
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
            Self::Io(e) => BinaryCodec::read_message(e),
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
    // The factory and lookahead exchange only a frame descriptor. The
    // alignment stays in one allocation through validation and handoff.
    record: Box<SAMRecord>,
    original: Option<Vec<u8>>,
    name_size: i16,
    cigar_count: i32,
    read_length: i32,
    name_length_valid: bool,
    cigar_length_valid: bool,
    read_length_valid: bool,
    cigar_decoded: bool,
    attributes_decoded: bool,
    scalars: Option<Box<ScalarTags>>,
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
        let record = SAMRecord::for_bam(header.into(), referenceID, mateReferenceID)?;
        Ok(Self::with_fields(
            record,
            coordinate,
            readNameLength,
            mappingQuality,
            cigarLen,
            flags,
            readLen,
            mateCoordinate,
            insertSize,
            restOfData,
        ))
    }

    // In line for the loop of the iterator, see `BAMRecordCodec::decode_fields`.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn with_fields(
        mut record: Box<SAMRecord>,
        coordinate: i32,
        readNameLength: i16,
        mappingQuality: i16,
        cigarLen: i32,
        flags: i32,
        readLen: i32,
        mateCoordinate: i32,
        insertSize: i32,
        restOfData: Vec<u8>,
    ) -> Self {
        record.setAlignmentStart(coordinate);
        record.setMappingQuality(i32::from(mappingQuality));
        record.setFlags(flags);
        record.setMateAlignmentStart(mateCoordinate);
        record.setInferredInsertSize(insertSize);
        Self {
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
            scalars: None,
            stale: false,
        }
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
                self.record
                    .setReadName(&*Self::decode_name(data, self.name_size)?);
            }
        }
        Ok(self.record.getReadName())
    }
    fn decode_name(data: &[u8], name_size: i16) -> Result<Cow<'_, str>> {
        let n = i32::from(name_size) - 1;
        let bytes = data.get(..n as usize).ok_or_else(|| {
            BAMRecordError::StringIndex(format!("offset 0, count {n}, length {}", data.len()))
        })?;
        let ascii = std::str::from_utf8(bytes).ok().filter(|s| s.is_ascii());
        Ok(ascii.map_or_else(|| StringUtil::bytesToString(bytes).into(), Cow::Borrowed))
    }
    pub fn setReadName<'a>(&mut self, name: impl Into<Option<&'a str>>) {
        self.record.setReadName(name);
        self.name_length_valid = false;
        self.stale = true;
    }
    pub(super) fn has_batch_bases(&self) -> bool {
        (1..=4096).contains(&self.read_length)
            && self
                .original
                .as_ref()
                .is_none_or(|b| b.len() <= 65536 && self.qualsOffset() as usize <= b.len())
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
                    let Some(bytes) = data.get(offset..).and_then(|d| d.get(..n.div_ceil(2)))
                    else {
                        SAMRecordError::check_array(self.read_length)?;
                        let bad = offset.max(data.len());
                        return Err(SAMRecordError::Index(format!(
                            "Index {bad} out of bounds for length {}",
                            data.len()
                        ))
                        .into());
                    };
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
                    let Some(bytes) = data.get(offset as usize..).and_then(|d| d.get(..n)) else {
                        SAMRecordError::check_array(self.read_length)?;
                        return Err(SAMRecordError::Index(format!(
                            "arraycopy: last source index {} out of bounds for byte[{}]",
                            self.tagOffset(),
                            data.len()
                        ))
                        .into());
                    };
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
            self.validate_new_cigar()?;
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
                self.record.report_cigar(self.record.getReadName())?;
            }
        }
        Ok(())
    }
    /// A CIGAR that was set as a text is validated when it is first asked for. That reads the
    /// name, which the inner record does not have before it is decoded.
    fn validate_new_cigar(&self) -> Result<()> {
        if let (None, Some(data)) = (self.record.getReadName(), &self.original) {
            if self.record.decode_new_cigar()? {
                let name = Self::decode_name(data, self.name_size)?;
                self.record.report_cigar(Some(&name))?;
            }
        }
        Ok(())
    }
    pub fn getCigar(&mut self) -> Result<&Cigar> {
        self.decodeCigar()?;
        self.validate_new_cigar()?;
        Ok(self.record.getCigar()?)
    }
    pub fn getCigarOrNull(&mut self) -> Result<Option<&Cigar>> {
        self.decodeCigar()?;
        self.validate_new_cigar()?;
        Ok(self.record.getCigarOrNull()?)
    }
    pub fn getCigarString(&mut self) -> Result<Option<&str>> {
        self.decodeCigar()?;
        Ok(self.record.getCigarString())
    }
    pub fn getAlignmentEnd(&mut self) -> Result<i32> {
        if !self.getReadUnmappedFlag() {
            self.getCigarOrNull()?;
        }
        Ok(self.record.getAlignmentEnd()?)
    }
    pub fn computeIndexingBin(&mut self) -> Result<i32> {
        if !self.getReadUnmappedFlag() {
            self.getCigarOrNull()?;
        }
        Ok(self.record.computeIndexingBin()?)
    }
    // Skim only the original attribute range. With distinct keys, the
    // decode order cannot affect lookup. The whole, untouched BAM payload
    // retains its wire order and integer widths even after a full decode.
    // Any edit still uses the ordinary list and writeTag.
    fn checkScalars(&mut self) -> Option<usize> {
        if self.attributes_decoded {
            return None;
        }
        let data = self.original.as_deref()?;
        let offset = usize::try_from(self.tagOffset()).ok()?;
        if self.scalars.is_none() {
            self.scalars = Some(Box::new(ScalarTags::skim(data.get(offset..)?)?));
        }
        Some(offset)
    }

    fn decodeAttributes(&mut self) -> Result<()> {
        if self.attributes_decoded {
            return Ok(());
        }
        self.scalars = None;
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
    // Equivalence: EQH-PACKED-TAGS
    pub fn getAttribute(&mut self, key: impl SAMAttributeKey) -> Result<Option<&SAMTagValue>> {
        if let Some(offset) = self.checkScalars() {
            let tag = key.binaryTag()?;
            if self
                .scalars
                .as_ref()
                .is_some_and(|index| index.can_lookup(tag))
            {
                let index = self.scalars.as_ref().expect("checked tag block");
                let bytes = &self.original.as_ref().expect("checked tag block")[offset..];
                let hit = index.find(bytes, tag).expect("exclusive lookup");
                return Ok(hit.map(SAMBinaryTagAndValue::value));
            }
            self.decodeAttributes()?;
            return Ok(self.record.getAttribute(tag)?);
        }
        self.decodeAttributes()?;
        Ok(self.record.getAttribute(key)?)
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
        self.decodeAttributes()?;
        self.record.setAttributeWithSign(key, value, unsigned)?;
        self.stale = true;
        Ok(())
    }
    pub fn setUnsignedArrayAttribute(
        &mut self,
        key: impl SAMAttributeKey,
        value: impl Into<SAMTagValue>,
    ) -> Result<()> {
        self.decodeAttributes()?;
        self.record.setUnsignedArrayAttribute(key, value)?;
        self.stale = true;
        Ok(())
    }
    pub fn clearAttributes(&mut self) -> Result<()> {
        if !self.attributes_decoded && self.scalars.is_none() {
            self.getCigarOrNull()?;
        }
        self.scalars = None;
        self.attributes_decoded = true;
        self.stale = true;
        self.record.clearAttributes();
        Ok(())
    }
    fn decode_through_qualities(&mut self) -> Result<()> {
        self.getReadName()?;
        self.getCigarOrNull()?;
        self.getReadBases()?;
        self.getBaseQualities()?;
        Ok(())
    }
    fn decodeAll(&mut self) -> Result<()> {
        self.decode_through_qualities()?;
        self.decodeAttributes()
    }
    // An eager query must report malformed records before filtering. Read the
    // name and CIGAR normally, including the long-CIGAR hook. Only plain,
    // complete frames can postpone allocating bases, qualities and tags.
    pub(super) fn canDeferEagerFields(&mut self) -> Result<bool> {
        self.can_defer_fields(false)
    }

    // Equivalence: EQH-DEFERRED-FIELDS
    pub(super) fn can_defer_fields(&mut self, arrays: bool) -> Result<bool> {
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
        Ok(BinaryTagCodec::complete_tags(&data[end as usize..], arrays))
    }
    // Equivalence: EQH-EAGER-SCALARS
    pub(super) fn eager_decode_with_scalar_tags(&mut self) -> Result<()> {
        self.decode_through_qualities()?;
        // At the very point of decodeAttributes, try the checked index. A CG,
        // duplicate key, array or incomplete field still takes the usual path.
        if let Some(offset) = self.checkScalars() {
            let input = &self.original.as_ref().expect("checked block")[offset..];
            let index = self.scalars.as_ref().expect("checked tags");
            if self.record.set_eager_scalar_tags(input, index) {
                self.attributes_decoded = true;
                self.scalars = None;
            }
        }
        self.finish_eager_decode()
    }
    pub fn eagerDecode(&mut self) -> Result<()> {
        self.decode_through_qualities()?;
        self.finish_eager_decode()
    }
    fn finish_eager_decode(&mut self) -> Result<()> {
        self.decodeAttributes()?;
        self.record.eagerDecode()?;
        self.original = None;
        Ok(())
    }
    pub fn getSAMString(&mut self) -> Result<String> {
        // A CIGAR that was set as a text is written as it is, without decoding it.
        self.getReadName()?;
        self.decodeCigar()?;
        self.record.tryGetCigarString()?;
        self.getReadBases()?;
        self.getBaseQualities()?;
        self.decodeAttributes()?;
        Ok(self.record.getSAMString()?)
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
        Ok(*self.intoRetainedRecord())
    }

    /// Transfer the frame without forcing fields that a coordinate-only
    /// filter does not need. Strict validation and eager reads happen earlier.
    pub(super) fn intoReaderRecord(self) -> Result<SAMRecord> {
        Ok(*self.into_boxed_reader_record())
    }

    /// For `SAMRecord::for_bam_after`, if nothing else of the record is needed
    pub(super) fn into_last(self) -> Box<SAMRecord> {
        self.record
    }
    pub(super) fn into_boxed_reader_record(mut self) -> Box<SAMRecord> {
        let offset = (!self.attributes_decoded).then(|| self.tagOffset());
        let scalars = self.scalars.take();
        let mut record = self.intoRetainedRecord();
        if let Some(offset) = offset {
            record.deferBAMAttributes(offset, scalars);
        }
        record
    }
    fn intoRetainedRecord(mut self) -> Box<SAMRecord> {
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
    pub(super) fn encodingFields(&self) -> &SAMRecord {
        &self.record
    }
    pub(super) fn decodedForEncoding(&mut self) -> Result<&mut SAMRecord> {
        // HTSJDK adds up the sizes of the tags before it reads the name.
        self.decodeAttributes()?;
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
    // Equivalence: EQH-PACKED-TAGS
    fn readGroup(&mut self) -> Result<(&SAMRecord, Option<&str>)> {
        if let Some(offset) = self.checkScalars() {
            let index = self.scalars.as_ref().expect("checked tag block");
            let bytes = &self.original.as_ref().expect("checked tag block")[offset..];
            return Ok((
                &self.record,
                index
                    .string(bytes, SAMTag::RG.getBinaryTag())
                    .expect("checked RG"),
            ));
        }
        self.decodeAttributes()?;
        Ok((&self.record, self.record.castString(SAMTag::RG)?))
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

// Equivalence: EQH-PACKED-VALIDATION
/// A record of a private pass, which is validated like any other, but keeps the fields in their
/// encoded form that are known to be valid without decoding them.
pub(super) struct PackedInput<'a> {
    record: &'a mut BAMRecord,
    /// Leave arrays among the tags, too, and any CIGAR of matches and single gaps.
    last: bool,
    checked: bool,
}
impl<'a> PackedInput<'a> {
    pub(super) fn new(record: &'a mut BAMRecord, last: bool) -> Self {
        Self {
            record,
            last,
            checked: false,
        }
    }

    /// The offset of the tags, if nothing was decoded and all fields before them are there.
    fn tags(&self) -> Option<usize> {
        let r = &*self.record;
        if r.stale
            || r.attributes_decoded
            || r.cigar_decoded
            || r.name_size <= 0
            || r.cigar_count < 0
            || r.read_length < 0
        {
            return None;
        }
        let n = i64::from(r.read_length);
        let offset = i64::from(r.name_size) + 4 * i64::from(r.cigar_count) + (n + 1) / 2 + n;
        let length = r.original.as_ref()?.len();
        (length <= i32::MAX as usize && offset <= length as i64).then_some(offset as usize)
    }

    /// Check a long block of tags as a whole. The inner option is the place of the read group.
    fn table_group(&self, offset: usize) -> Option<Option<std::ops::Range<usize>>> {
        let tags = &self.record.original.as_ref()?[offset..];
        if !self.last || tags.len() <= 256 {
            return None;
        }
        let mut group = None;
        let width = self.record.read_length as usize;
        BinaryTagCodec::scan_ascii_tags(tags, width, |key, text, start| {
            if key == SAMTag::RG.getBinaryTag() {
                let start = offset + start + 3;
                group = Some(start..start + text?.len());
            }
            Some(())
        })?;
        Some(group)
    }

    /// Whether the CIGAR is M ((I | D) M)* over the read, inside of the reference. There are no
    /// zero lengths, and it cannot stand for a longer one in the tag CG.
    fn has_plain_cigar(&self) -> Option<()> {
        let r = &*self.record;
        if r.getReadUnmappedFlag()
            || r.cigar_count % 2 != 1
            || !(1..i32::MAX).contains(&r.read_length)
        {
            return None;
        }
        let data = r.original.as_ref()?;
        let n = r.name_size as usize;
        let name = data.get(..n)?.strip_suffix(&[0])?;
        if name.is_empty() || !name.is_ascii() || name.contains(&0) {
            return None;
        }
        let (words, _) = data
            .get(n..usize::try_from(r.basesOffset()).ok()?)?
            .as_chunks::<4>();
        let start = r.record.getAlignmentStart();
        let (mut read, mut end) = (0i32, start);
        for (i, word) in words.iter().enumerate() {
            let word = u32::from_le_bytes(*word);
            let length = (word >> 4) as i32;
            if length == 0 {
                return None;
            }
            match (i % 2, word & 15) {
                (0, 0) => {
                    read = read.checked_add(length)?;
                    end = end.checked_add(length)?;
                }
                (1, 1) => read = read.checked_add(length)?,
                (1, 2) => end = end.checked_add(length)?,
                _ => return None,
            }
        }
        let sequence = r
            .getHeader()?
            .getSequenceByIndex(r.getReferenceIndex().ok()?)?;
        (read == r.read_length && start > 0 && end - 1 <= sequence.getSequenceLength())
            .then_some(())
    }
}
impl super::sam_record::ValidationInput for PackedInput<'_> {
    type Error = BAMRecordError;
    fn fields(&self) -> &SAMRecord {
        &self.record.record
    }
    fn diagnosticReadName(&mut self) -> Result<Option<&str>> {
        self.record.getReadName()
    }
    fn cigarLength(&self) -> Result<i32> {
        self.record.getCigarLength()
    }
    fn readGroup(&mut self) -> Result<(&SAMRecord, Option<&str>)> {
        if let Some(offset) = self.tags() {
            if let Some(group) = self.table_group(offset) {
                self.checked = true;
                let data = self.record.original.as_ref().expect("checked block");
                let group = group.map(|text| std::str::from_utf8(&data[text]).expect("ASCII"));
                return Ok((&self.record.record, group));
            }
            self.checked = self.record.checkScalars().is_some();
        }
        self.record.readGroup()
    }
    fn readLength(&self) -> i32 {
        self.record.getReadLength()
    }
    fn qualities(&mut self) -> Result<Option<&[u8]>> {
        self.record.getBaseQualities()
    }
    fn cigarReadLength(&mut self) -> Result<i32> {
        self.record.cigarReadLength()
    }
    fn checkedLengths(&mut self) -> (Option<i32>, Option<i32>) {
        let length = self.record.read_length;
        if !self.checked || length <= 0 || self.record.record.getBaseQualities().is_some() {
            return (None, None);
        }
        let quals = usize::try_from(self.record.qualsOffset()).ok();
        let data = self.record.original.as_deref();
        let quals = match quals.and_then(|start| data?.get(start)) {
            Some(0xff) => 0,
            Some(_) => length,
            None => return (None, None),
        };
        let single = self.record.cigar_count == 1;
        if !(single || self.last) || self.has_plain_cigar().is_none() {
            return (self.last.then_some(quals), None);
        }
        if single {
            // A query asks for it next.
            if let Ok(cigar) = CigarElement::new(length, CigarOperator::M) {
                self.record.record.setCigar(Cigar::single(cigar));
                self.record.cigar_decoded = true;
            }
        }
        (Some(quals), Some(length))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_that_java_has_no_array_for_is_an_error_of_the_vm() {
        for (length, class) in [
            (i32::MAX, "java.lang.OutOfMemoryError"),
            (400, "java.lang.ArrayIndexOutOfBoundsException"),
            (-1, "java.lang.NegativeArraySizeException"),
        ] {
            let mut record = BAMRecord::new(
                None,
                -1,
                0,
                2,
                0,
                0,
                0,
                4,
                length,
                -1,
                0,
                0,
                vec![b'r', 0, 1, 2],
            )
            .unwrap();
            assert_eq!(record.getBaseQualities().unwrap_err().className(), class);
            assert_eq!(record.getReadBases().unwrap_err().className(), class);
        }
    }
}
