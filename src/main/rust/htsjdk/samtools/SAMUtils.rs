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

//! SAM operations shared by record processing, CIGAR validation and
//! header clients. The Java overloads for individual scores, byte ranges,
//! streams and explicit clipping lengths have separate Rust method names.
#![allow(non_snake_case)]

use super::{
    cram::{
        build::CramIO,
        common::CramVersions,
        io::{CramInput, InputStreamUtils},
        structure::{block::Block, CompressorCache, Container, ContainerHeader},
    },
    seekablestream::{SeekablePathStream, SeekableStream},
    util::{
        BinaryCodec, BufferedLineReader, CigarUtil, CoordMath, GzipCodec, IOUtil,
        RuntimeEOFException, StringUtil,
    },
    AlignmentBlock, BAMFileReader, BAMFileReaderError, Cigar, CigarOperator as Op,
    GenomicIndexUtil, SAMAttributeError, SAMException, SAMFileHeader, SAMFlag,
    SAMHeaderRecordComparator, SAMProgramRecord, SAMReadGroupRecord as Group, SAMRecord,
    SAMRecordError, SAMSequenceRecord, SAMTag, SAMTagValue as Value, SAMTextHeaderCodec,
    SAMValidationError as Validation, SAMValidationErrorType as Kind, SamReader, SamReaderError,
    SamReaderFactory, SamReaderFactoryError, SamStreams, TextCigarCodec, TextTagCodec,
    ValidationStringency as Policy,
};
use crate::throwable::is_io_exception;
use md5::{Digest, Md5};
use std::{borrow::Cow, error::Error, fmt, io, path::Path};

#[derive(Debug)]
pub enum SAMUtilsError {
    Record(SAMRecordError),
    Reader(Box<SamReaderError>),
    Sam(SAMException),
    Eof(RuntimeEOFException),
    NegativeArraySize(i32),
    Capacity,
}
type Failure = SAMUtilsError;
type Result<T> = std::result::Result<T, Failure>;

impl SAMUtilsError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Record(e) => e.className(),
            Self::Reader(e) => e.className(),
            Self::Sam(e) => e.getClassName(),
            Self::Eof(e) => e.getClassName(),
            Self::NegativeArraySize(_) => "java.lang.NegativeArraySizeException",
            Self::Capacity => "java.lang.OutOfMemoryError",
        }
    }
    pub fn getMessage(&self) -> String {
        self.to_string()
    }
    pub fn getMessageOrNull(&self) -> Option<String> {
        match self {
            Self::Record(e) => e.getMessageOrNull().map(str::to_owned),
            _ => Some(self.to_string()),
        }
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Sam(e) => e.getCause(),
            Self::Eof(e) => e.getCause(),
            Self::Reader(e) => e.source(),
            _ => None,
        }
    }
    fn sam(msg: impl Into<String>) -> Self {
        Self::Sam(SAMException::withMessage(msg))
    }
    fn invalid(msg: impl Into<String>) -> Self {
        Self::Record(SAMRecordError::IllegalArgument(msg.into()))
    }
    fn null(msg: &str) -> Self {
        Self::Record(SAMRecordError::NullPointer(msg.into()))
    }
    fn bounds(index: i32, len: usize) -> Self {
        Self::Record(SAMRecordError::Index(format!(
            "Index {index} out of bounds for length {len}"
        )))
    }
    // `catch (IOException)` wraps. Any other exception gets through as it is.
    fn eof(e: io::Error) -> Self {
        if is_io_exception(&e) {
            Self::Eof(RuntimeEOFException::withCause(e))
        } else {
            e.into()
        }
    }
    fn offset(e: BAMFileReaderError) -> Self {
        match e {
            BAMFileReaderError::Io(cause) => Self::eof(cause),
            other => other.into(),
        }
    }
}
impl fmt::Display for SAMUtilsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Record(e) => fmt::Display::fmt(e, f),
            Self::Reader(e) => fmt::Display::fmt(e, f),
            Self::Sam(e) => fmt::Display::fmt(e, f),
            Self::Eof(e) => fmt::Display::fmt(e, f),
            Self::NegativeArraySize(n) => fmt::Display::fmt(n, f),
            Self::Capacity => f.write_str("Requested array size exceeds VM limit"),
        }
    }
}
impl Error for SAMUtilsError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.getCause()
    }
}
impl From<SAMRecordError> for SAMUtilsError {
    fn from(e: SAMRecordError) -> Self {
        Self::Record(e)
    }
}
impl From<SAMAttributeError> for SAMUtilsError {
    fn from(e: SAMAttributeError) -> Self {
        Self::Record(e.into())
    }
}
impl From<SamReaderError> for SAMUtilsError {
    fn from(e: SamReaderError) -> Self {
        Self::Reader(Box::new(e))
    }
}
impl From<SamReaderFactoryError> for SAMUtilsError {
    fn from(e: SamReaderFactoryError) -> Self {
        match e {
            SamReaderFactoryError::Reader(e) => Self::Reader(Box::new(e)),
            SamReaderFactoryError::Runtime(message) => Self::Sam(SAMException::withClassName(
                "java.lang.RuntimeException",
                message,
            )),
        }
    }
}
impl From<BAMFileReaderError> for SAMUtilsError {
    fn from(e: BAMFileReaderError) -> Self {
        SamReaderError::from(e).into()
    }
}
impl From<io::Error> for SAMUtilsError {
    fn from(e: io::Error) -> Self {
        SamReaderError::from(e).into()
    }
}

const BASES: &[u8; 16] = b"=ACMGRSVTWYHKDBN";
const NIBBLES: [u8; 256] = {
    let mut values = [u8::MAX; 256];
    let mut i = 0;
    while i < BASES.len() {
        values[BASES[i] as usize] = i as u8;
        values[BASES[i].to_ascii_lowercase() as usize] = i as u8;
        i += 1;
    }
    values[b'.' as usize] = 15;
    values
};
const PAIRS: [[u8; 2]; 256] = {
    let mut pairs = [[0; 2]; 256];
    let mut i = 0;
    while i < pairs.len() {
        pairs[i] = [BASES[i >> 4], BASES[i & 15]];
        i += 1;
    }
    pairs
};
fn nibble(base: u8, side: &str) -> Result<u8> {
    let code = NIBBLES[base as usize];
    if code == u8::MAX {
        let signed = base as i8;
        let symbol =
            char::from_u32(u32::from(signed as u16)).unwrap_or(char::REPLACEMENT_CHARACTER);
        return Err(Failure::invalid(format!(
            "Bad base passed to charToCompressedBase{side}: {symbol}({signed})"
        )));
    }
    Ok(code)
}
fn checked_length(length: i32) -> Result<usize> {
    if length > i32::MAX - 2 {
        return Err(Failure::Capacity);
    }
    usize::try_from(length).map_err(|_| Failure::NegativeArraySize(length))
}
fn character(code: u16) -> Result<i32> {
    if !(33..=126).contains(&code) {
        // Java prints half of a surrogate pair as a question mark.
        let ch = char::from_u32(u32::from(code)).unwrap_or('?');
        return Err(Failure::invalid(format!("Invalid fastq character: {ch}")));
    }
    Ok(i32::from(code) - 33)
}

pub struct SAMUtils;
impl SAMUtils {
    pub const MAX_PHRED_SCORE: i32 = 93;
    pub fn bytesToCompressedBases(bases: &[u8]) -> Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(bases.len().div_ceil(2));
        for pair in bases.chunks(2) {
            let high = nibble(pair[0], "High")? << 4;
            let low = if pair.len() == 2 {
                nibble(pair[1], "Low")?
            } else {
                0
            };
            bytes.push(high | low);
        }
        Ok(bytes)
    }
    pub fn compressedBasesToBytes(length: i32, packed: &[u8], offset: i32) -> Result<Vec<u8>> {
        let n = checked_length(length)?;
        if n == 0 {
            return Ok(Vec::new());
        }
        let start = offset as usize;
        let input = packed
            .get(start..)
            .ok_or_else(|| Failure::bounds(offset, packed.len()))?;
        if start == packed.len() || input.len() < n.div_ceil(2) {
            return Err(Failure::bounds(packed.len() as i32, packed.len()));
        }
        Ok(Self::unpackBases(&input[..n.div_ceil(2)], n))
    }
    // The caller has validated the range and supplied exactly the packed
    // bytes. Decode both nibbles at once, dropping any final padding nibble.
    pub(super) fn unpackBases(packed: &[u8], length: usize) -> Vec<u8> {
        debug_assert_eq!(packed.len(), length.div_ceil(2));
        let mut bases = packed
            .iter()
            .map(|&b| PAIRS[b as usize])
            .collect::<Vec<_>>()
            .into_flattened();
        bases.truncate(length);
        bases
    }
    pub(super) fn unpack_into_pairs(packed: &[u8], output: &mut [[u8; 2]]) {
        debug_assert_eq!(packed.len(), output.len());
        for (&byte, bases) in packed.iter().zip(output) {
            *bases = PAIRS[byte as usize];
        }
    }
    pub fn normalizeBases(bases: &mut [u8]) {
        for b in bases {
            *b = if *b == b'.' {
                b'N'
            } else {
                StringUtil::toUpperCase(*b)
            };
        }
    }
    pub fn phredToFastq<'a>(data: impl Into<Option<&'a [u8]>>) -> Result<Option<String>> {
        data.into()
            .map(|scores| Self::phredToFastqRange(scores, 0, scores.len() as i32))
            .transpose()
    }
    pub fn phredToFastqRange(buffer: &[u8], offset: i32, length: i32) -> Result<String> {
        let n = checked_length(length)?;
        let mut out = String::with_capacity(n.min(buffer.len()));
        for i in 0..length {
            let index = offset.wrapping_add(i);
            let b = *buffer
                .get(index as usize)
                .ok_or_else(|| Failure::bounds(index, buffer.len()))?;
            out.push(Self::phredToFastqScore(i32::from(b))?);
        }
        Ok(out)
    }
    pub fn phredToFastqScore(score: i32) -> Result<char> {
        if !(0..=Self::MAX_PHRED_SCORE).contains(&score) {
            return Err(Failure::invalid(format!(
                "Cannot encode phred score: {score}"
            )));
        }
        Ok(char::from((score + 33) as u8))
    }
    pub fn fastqToPhred<'a>(fastq: impl Into<Option<&'a str>>) -> Result<Option<Vec<u8>>> {
        fastq
            .into()
            .map(|s| {
                // Characters that are in range are single bytes.
                if s.bytes().all(|b| b.is_ascii_graphic()) {
                    return Ok(s.bytes().map(|b| b - 33).collect());
                }
                s.encode_utf16()
                    .map(|ch| character(ch).map(|q| q as u8))
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()
    }
    pub fn fastqToPhredInPlace(fastq: &mut [u8]) -> Result<()> {
        for b in fastq {
            *b = character(u16::from(*b))? as u8;
        }
        Ok(())
    }
    pub fn fastqToPhredChar(ch: char) -> Result<i32> {
        if ch as u32 > u16::MAX as u32 {
            return Err(Failure::invalid(format!("Invalid fastq character: {ch}")));
        }
        character(ch as u16)
    }
    #[deprecated(note = "Use GenomicIndexUtil::regionToBin")]
    pub fn reg2bin(beg: i32, end: i32) -> i32 {
        GenomicIndexUtil::regionToBin(beg, end)
    }

    pub fn processValidationErrors(
        errors: Option<&mut [Validation]>,
        index: i64,
        policy: Policy,
    ) -> Result<()> {
        Self::processValidationErrorsWithWarnings(errors, index, policy, |message| {
            crate::err_println!("{message}")
        })
    }
    /// Set the number on every error even when STRICT reports only the first.
    pub fn processValidationErrorsWithWarnings(
        errors: Option<&mut [Validation]>,
        index: i64,
        policy: Policy,
        mut warn: impl FnMut(&str),
    ) -> Result<()> {
        if let Some(errors) = errors {
            for e in errors.iter_mut() {
                e.setRecordNumber(index);
            }
            for e in errors.iter() {
                Self::processValidationErrorWithWarnings(e, policy, &mut warn)?;
            }
        }
        Ok(())
    }
    pub fn processValidationError(error: &Validation, policy: Policy) -> Result<()> {
        Self::processValidationErrorWithWarnings(error, policy, |message| {
            crate::err_println!("{message}")
        })
    }
    pub fn processValidationErrorWithWarnings(
        error: &Validation,
        policy: Policy,
        mut warn: impl FnMut(&str),
    ) -> Result<()> {
        match policy {
            Policy::STRICT => {
                return Err(SAMRecordError::Format(format!("SAM validation error: {error}")).into())
            }
            Policy::LENIENT => warn(&format!("Ignoring SAM validation error: {error}")),
            Policy::SILENT => {}
        }
        Ok(())
    }

    /// Read only the header of a local SAM, gzipped SAM, BAM, or CRAM file.
    /// Neither alignments nor reference bases are read.
    pub fn calculateReadGroupRecordChecksum(
        input: impl AsRef<Path>,
        reference_fasta: Option<&Path>,
    ) -> Result<String> {
        let path = input.as_ref();
        // This opens the reference, its index and its dictionary, which has to
        // succeed even if nothing reads them.
        let mut factory = SamReaderFactory::makeDefault();
        factory.referenceSequenceNullable(reference_fasta)?;
        if path.is_file() {
            let mut probe = InputStreamUtils::fromSeekable(SeekablePathStream::new(path)?);
            if SamStreams::isCRAMFile(&mut probe)? {
                let header = read_cram_header(&mut probe, &path.to_string_lossy())?;
                return Ok(Self::calculateReadGroupRecordChecksumFromHeader(&header));
            }
        }
        let reader = factory.open(path)?;
        let header = reader
            .getFileHeader()
            .ok_or_else(|| Failure::sam("Missing SAM file header"))?;
        Ok(Self::calculateReadGroupRecordChecksumFromHeader(header))
    }

    pub fn calculateReadGroupRecordChecksumFromHeader(header: &SAMFileHeader) -> String {
        let comparator = SAMHeaderRecordComparator::new([
            Group::PLATFORM_UNIT_TAG,
            Group::LIBRARY_TAG,
            Group::DATE_RUN_PRODUCED_TAG,
            Group::READ_GROUP_SAMPLE_TAG,
            Group::SEQUENCING_CENTER_TAG,
            Group::PLATFORM_TAG,
            Group::DESCRIPTION_TAG,
            Group::READ_GROUP_ID_TAG,
        ]);
        let mut groups: Vec<_> = header.getReadGroups().iter().collect();
        groups.sort_by(|a, b| comparator.compare(*a, *b).cmp(&0));
        let mut digest = Md5::new();
        for group in groups {
            let mut attrs: Vec<_> = group.getAttributes().iter().collect();
            attrs.sort_unstable_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            for (key, value) in attrs {
                if key != Group::READ_GROUP_ID_TAG {
                    digest.update(key.as_bytes());
                    digest.update(value.as_bytes());
                }
            }
        }
        format!("{:x}", digest.finalize())
    }
    pub fn chainSAMProgramRecord(
        header: &SAMFileHeader,
        program: &mut SAMProgramRecord,
    ) -> Result<()> {
        let programs = header.getProgramRecords();
        for pg in programs {
            let id=pg.getProgramGroupId().ok_or_else(||Failure::null("Cannot invoke \"String.equals(Object)\" because the return value of \"htsjdk.samtools.SAMProgramRecord.getProgramGroupId()\" is null"))?;
            if Some(id) != program.getProgramGroupId()
                && !programs
                    .iter()
                    .any(|other| other.getPreviousProgramGroupId() == Some(id))
            {
                program.setPreviousProgramGroupId(Some(id));
                break;
            }
        }
        Ok(())
    }
    pub fn makeReadUnmapped(record: &mut SAMRecord) -> Result<()> {
        if record.getReadNegativeStrandFlag() {
            record.reverseComplementInPlace(true)?;
            record.setReadNegativeStrandFlag(false);
        }
        record.setDuplicateReadFlag(false);
        record.setReferenceIndex(SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX)?;
        record.setAlignmentStart(SAMRecord::NO_ALIGNMENT_START);
        record.setCigarString(SAMRecord::NO_ALIGNMENT_CIGAR);
        record.setMappingQuality(SAMRecord::NO_MAPPING_QUALITY);
        record.setInferredInsertSize(0);
        record.setSecondaryAlignment(false);
        record.setSupplementaryAlignmentFlag(false);
        record.setProperPairFlag(false);
        record.setReadUnmappedFlag(true);
        Ok(())
    }
    pub fn makeReadUnmappedWithOriginalTags(record: &mut SAMRecord) -> Result<()> {
        if !Self::hasOriginalMappingInformation(record)? {
            // A late CIGAR error leaves OP installed on the original record.
            record.setAttribute(SAMTag::OP, Value::Integer(record.getAlignmentStart()))?;
            let cigar = record.tryGetCigarString()?.map(Value::from);
            record.setAttribute(SAMTag::OC, cigar)?;
            record.setAttribute(SAMTag::OF, Value::Integer(record.getFlags()))?;
            record.setAttribute(SAMTag::OR, Value::from(record.getReferenceName()))?;
        }
        Self::makeReadUnmapped(record)
    }
    pub fn hasOriginalMappingInformation(record: &SAMRecord) -> Result<bool> {
        for tag in [SAMTag::OP, SAMTag::OC, SAMTag::OF, SAMTag::OR] {
            if record.hasAttribute(tag)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub fn cigarMapsNoBasesToRef(cigar: &Cigar) -> bool {
        !cigar
            .getCigarElements()
            .iter()
            .any(|e| e.getOperator().isAlignment())
    }
    pub fn recordMapsEntirelyBeyondEndOfReference(record: &SAMRecord) -> Result<bool> {
        let Some(header) = record.getHeader() else {
            return Err(Failure::sam(format!(
                "A non-null SAMHeader is required to resolve the mapping position: {}",
                record.tryGetReadName()?.unwrap_or("null")
            )));
        };
        let seq=header.getSequenceByIndex(record.getReferenceIndex()?).ok_or_else(||Failure::null("Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceLength()\" because the return value of \"htsjdk.samtools.SAMFileHeader.getSequence(int)\" is null"))?;
        Ok(seq.getSequenceLength() < record.getAlignmentStart())
    }
    pub fn compareMapqs(a: i32, b: i32) -> i32 {
        match (a, b) {
            _ if a == b => 0,
            (0, _) => -1,
            (_, 0) => 1,
            (255, _) => -1,
            (_, 255) => 1,
            _ => a.wrapping_sub(b),
        }
    }
    pub fn combineMapqs(a: i32, b: i32) -> i32 {
        let scale = |value: i32| {
            if value == 255 {
                1
            } else {
                value.wrapping_mul(100)
            }
        };
        scale(a).wrapping_add(scale(b))
    }
    pub fn findVirtualOffsetOfFirstRecordInBam(file: impl AsRef<Path>) -> Result<i64> {
        BAMFileReader::findVirtualOffsetOfFirstRecord(file).map_err(Failure::offset)
    }
    pub fn findVirtualOffsetOfFirstRecordInBamPath(path: impl AsRef<Path>) -> Result<i64> {
        let path = path.as_ref();
        let stream = SeekablePathStream::new(path).map_err(IOUtil::unopened(path));
        let mut stream = stream.map_err(Failure::eof)?;
        Self::findVirtualOffsetOfFirstRecordInBamStream(&mut stream)
    }
    pub fn findVirtualOffsetOfFirstRecordInBamStream(
        stream: &mut dyn SeekableStream,
    ) -> Result<i64> {
        BAMFileReader::findVirtualOffsetOfFirstRecordInStream(stream).map_err(Failure::offset)
    }

    pub fn getAlignmentBlocks<'a>(
        cigar: impl Into<Option<&'a Cigar>>,
        start: i32,
        _cigar_type_name: &str,
    ) -> Vec<AlignmentBlock> {
        let mut blocks = Vec::new();
        let mut query = 1i32;
        let mut reference = start;
        if let Some(cigar) = cigar.into() {
            for e in cigar.getCigarElements() {
                let op = e.getOperator();
                let n = e.getLength();
                if op.isAlignment() {
                    blocks.push(AlignmentBlock::new(query, reference, n));
                }
                if op.consumesReadBases() {
                    query = query.wrapping_add(n);
                }
                if op.consumesReferenceBases() {
                    reference = reference.wrapping_add(n);
                }
            }
        }
        blocks
    }
    pub fn getUnclippedStart(start: i32, cigar: &Cigar) -> i32 {
        cigar
            .getCigarElements()
            .iter()
            .take_while(|e| e.getOperator().isClipping())
            .fold(start, |pos, e| pos.wrapping_sub(e.getLength()))
    }
    pub fn getUnclippedEnd(end: i32, cigar: &Cigar) -> i32 {
        cigar
            .getCigarElements()
            .iter()
            .rev()
            .take_while(|e| e.getOperator().isClipping())
            .fold(end, |pos, e| pos.wrapping_add(e.getLength()))
    }
    pub fn getMateCigarString(record: &SAMRecord) -> Result<Option<&str>> {
        Ok(record.getStringAttribute(SAMTag::MC)?)
    }
    pub fn getMateCigar(record: &SAMRecord) -> Result<Option<Cigar>> {
        Self::getMateCigarWithValidation(record, false)
    }
    pub fn getMateCigarWithValidation(record: &SAMRecord, validate: bool) -> Result<Option<Cigar>> {
        let Some(text) = Self::getMateCigarString(record)? else {
            return Ok(None);
        };
        let cigar = decode_cigar(text)?;
        if validate && record.getValidationStringency() != Policy::SILENT {
            let blocks =
                Self::getAlignmentBlocks(&cigar, record.getMateAlignmentStart(), "mate cigar");
            let mut errors = Self::validateCigar(
                record,
                &cigar,
                record.getMateReferenceIndex()?,
                &blocks,
                -1,
                "Mate CIGAR",
            )?;
            Self::processValidationErrors(
                errors.as_deref_mut(),
                -1,
                record.getValidationStringency(),
            )?;
        }
        Ok(Some(cigar))
    }
    pub fn getMateCigarLength(record: &SAMRecord) -> Result<i32> {
        Ok(Self::getMateCigar(record)?.map_or(0, |c| c.numCigarElements()))
    }
    pub fn getMateAlignmentEnd(record: &SAMRecord) -> Result<i32> {
        let cigar = require_mate_cigar(record, "getMateAlignmentEnd")?;
        Ok(CoordMath::getEnd(
            record.getMateAlignmentStart(),
            cigar.getReferenceLength(),
        ))
    }
    pub fn getMateUnclippedStart(record: &SAMRecord) -> Result<i32> {
        let cigar = require_mate_cigar(record, "getMateUnclippedStart")?;
        Ok(Self::getUnclippedStart(
            record.getMateAlignmentStart(),
            &cigar,
        ))
    }
    pub fn getMateUnclippedEnd(record: &SAMRecord) -> Result<i32> {
        let cigar = require_mate_cigar(record, "getMateUnclippedEnd")?;
        let end = CoordMath::getEnd(record.getMateAlignmentStart(), cigar.getReferenceLength());
        Ok(Self::getUnclippedEnd(end, &cigar))
    }
    pub fn getMateAlignmentBlocks(record: &SAMRecord) -> Result<Vec<AlignmentBlock>> {
        let cigar = Self::getMateCigar(record)?;
        Ok(Self::getAlignmentBlocks(
            cigar.as_ref(),
            record.getMateAlignmentStart(),
            "mate cigar",
        ))
    }
    pub fn validateCigar(
        record: &SAMRecord,
        cigar: &Cigar,
        reference_index: impl Into<Option<i32>>,
        blocks: &[AlignmentBlock],
        number: i64,
        label: &str,
    ) -> Result<Option<Vec<Validation>>> {
        let mut errors = cigar.isValid(record.tryGetReadName()?, number);
        let index = reference_index.into().ok_or_else(|| {
            Failure::null(
                "Cannot invoke \"java.lang.Integer.intValue()\" because \"referenceIndex\" is null",
            )
        })?;
        if index != SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            let failure = if let Some(header) = record.getHeader() {
                let sequence=header.getSequenceByIndex(index).ok_or_else(||Failure::null("Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceLength()\" because \"sequence\" is null"))?;
                let limit = sequence.getSequenceLength();
                if blocks.iter().any(|block| {
                    CoordMath::getEnd(block.getReferenceStart(), block.getLength()) > limit
                }) {
                    Some((
                        Kind::CIGAR_MAPS_OFF_REFERENCE,
                        format!("{label} M operator maps off end of reference"),
                    ))
                } else {
                    None
                }
            } else {
                Some((
                    Kind::MISSING_HEADER,
                    format!(
                        "{label} A non-null SAMHeader is required to validate cigar elements for: "
                    ),
                ))
            };
            if let Some((kind, message)) = failure {
                errors
                    .get_or_insert_with(Vec::new)
                    .push(Validation::withRecordNumber(
                        kind,
                        Some(&message),
                        record.tryGetReadName()?,
                        number,
                    ));
            }
        }
        Ok(errors)
    }
    pub fn validateMateCigar(record: &SAMRecord, number: i64) -> Result<Option<Vec<Validation>>> {
        if record.getValidationStringency() == Policy::SILENT {
            return Ok(None);
        }
        let Some(text) = Self::getMateCigarString(record)? else {
            return Ok(None);
        };
        if record.getReadPairedFlag() && !record.getMateUnmappedFlag()? {
            // The presence check already located MC. Decode the same string
            // only after checking the flags, just like getMateCigar.
            let cigar = decode_cigar(text)?;
            let start = record.getMateAlignmentStart();
            // A single alignment operator produces one block at read offset
            // one. Keep the common case on the stack, with the same validator.
            let single;
            let other;
            let blocks: &[AlignmentBlock] = match cigar.getCigarElements() {
                [one] if one.getOperator().isAlignment() => {
                    single = AlignmentBlock::new(1, start, one.getLength());
                    std::slice::from_ref(&single)
                }
                _ => {
                    other = Self::getAlignmentBlocks(&cigar, start, "mate cigar");
                    &other
                }
            };
            return Self::validateCigar(
                record,
                &cigar,
                record.getMateReferenceIndex()?,
                blocks,
                number,
                "Mate CIGAR",
            );
        }
        let message = if record.getReadPairedFlag() {
            "Mate CIGAR String (MC Attribute) present for a read whose mate is unmapped"
        } else {
            "Mate CIGAR String (MC Attribute) present for a read that is not paired"
        };
        Ok(Some(vec![Validation::withRecordNumber(
            Kind::MATE_CIGAR_STRING_INVALID_PRESENCE,
            Some(message),
            record.tryGetReadName()?,
            number,
        )]))
    }
    pub fn hasMateCigar(record: &SAMRecord) -> Result<bool> {
        Ok(record.getReadPairedFlag()
            && !record.getMateUnmappedFlag()?
            && Self::getMateCigarString(record)?.is_some())
    }
    pub fn getCanonicalRecordName(record: &SAMRecord) -> Result<Option<String>> {
        Ok(match record.getStringAttribute(SAMTag::RG)? {
            Some(group) => Some(format!(
                "{group}:{}",
                record.tryGetReadName()?.unwrap_or("null")
            )),
            None => record.tryGetReadName()?.map(str::to_owned),
        })
    }
    pub fn getNumOverlappingAlignedBasesToClip(record: &SAMRecord) -> Result<i32> {
        if !record.getReadPairedFlag()
            || record.getReadUnmappedFlag()
            || record.getMateUnmappedFlag()?
        {
            return Ok(0);
        }
        let mate = record.getMateAlignmentStart();
        let mut pos = record.getAlignmentStart();
        if mate < pos || mate == pos && record.getFirstOfPairFlag()? {
            return Ok(0);
        }
        let mut clip = 0i32;
        for e in record.getCigar()?.getCigarElements() {
            let op = e.getOperator();
            let width = if op.consumesReferenceBases() {
                e.getLength()
            } else {
                0
            };
            let next = pos.wrapping_add(width);
            if mate <= next.wrapping_sub(1) {
                // Upstream handles M separately. Explicit EQ and X consume
                // their entire read length once the element overlaps.
                let bases = match op {
                    Op::M if mate < pos => width,
                    Op::M => next.wrapping_sub(mate),
                    Op::I | Op::EQ | Op::X => e.getLength(),
                    _ => 0,
                };
                clip = clip.wrapping_add(bases);
            }
            pos = next;
        }
        Ok(clip.max(0))
    }
    /// Return the borrowed input if unchanged or modified in place. If a
    /// change is needed and no_side_effects is set, return a shallow clone.
    pub fn clipOverlappingAlignedBases(
        record: &mut SAMRecord,
        no_side_effects: bool,
    ) -> Result<Cow<'_, SAMRecord>> {
        let amount = Self::getNumOverlappingAlignedBasesToClip(record)?;
        Self::clipOverlappingAlignedBasesBy(record, amount, no_side_effects)
    }
    pub fn clipOverlappingAlignedBasesBy(
        record: &mut SAMRecord,
        amount: i32,
        no_side_effects: bool,
    ) -> Result<Cow<'_, SAMRecord>> {
        if amount <= 0 || record.getReadUnmappedFlag() || record.getMateUnmappedFlag()? {
            return Ok(Cow::Borrowed(record));
        }
        if no_side_effects {
            let mut copy = record.clone();
            clip(&mut copy, amount)?;
            Ok(Cow::Owned(copy))
        } else {
            clip(record, amount)?;
            Ok(Cow::Borrowed(record))
        }
    }
    pub const fn isValidUnsignedIntegerAttribute(value: i64) -> bool {
        value >= 0 && value <= BinaryCodec::MAX_UINT
    }
    /// Decode the SA tag, preserving the original template's shared base
    /// and quality buffers. A strand change reverses those buffers in place.
    pub fn getOtherCanonicalAlignments<'a>(
        record: impl Into<Option<&'a SAMRecord>>,
    ) -> Result<Vec<SAMRecord>> {
        let record = record
            .into()
            .ok_or_else(|| Failure::invalid("record is null"))?;
        let header = record
            .getHeader()
            .ok_or_else(|| Failure::invalid("record.getHeader() is null"))?;
        let Some(value) = record.getAttribute(SAMTag::SA)? else {
            return Ok(Vec::new());
        };
        let Value::String(sa) = value else {
            return Err(Failure::sam(format!(
                "Expected a String for attribute 'SA' but got class {}. Record: {}",
                value.className(),
                record.toString()?
            )));
        };
        let base_flags = record.getFlags()
            & !(SAMFlag::PROPER_PAIR.intValue()
                | SAMFlag::SUPPLEMENTARY_ALIGNMENT.intValue()
                | SAMFlag::READ_REVERSE_STRAND.intValue());
        let mut alignments = Vec::new();
        for (index, part) in sa.split(';').enumerate() {
            if part.is_empty() {
                continue;
            }
            let fields: Vec<_> = part.trim_end_matches(',').split(',').collect();
            let [name, pos, strand, cigar, mapq, nm] = fields.as_slice() else {
                return Err(Failure::sam(format!(
                    "Bad 'SA' attribute in {part}. Record: {}",
                    record.toString()?
                )));
            };
            let mut other = record.newAlignmentForSameRead();
            let mate_mapped = record.getReadPairedFlag() && !record.getMateUnmappedFlag()?;
            if mate_mapped {
                other.setMateReferenceIndex(record.getMateReferenceIndex()?)?;
                other.setMateAlignmentStart(record.getMateAlignmentStart());
            }
            let tid = header.getSequenceIndex(*name);
            if tid == -1 {
                return Err(Failure::sam(format!(
                    "Unknown contig in {part}. Record: {}",
                    record.toString()?
                )));
            }
            other.setReferenceIndex(tid)?;
            let start = sa_integer(record, part, "POS", pos)?;
            other.setAlignmentStart(start);
            if mate_mapped && record.getMateReferenceIndex()? == tid {
                other.setInferredInsertSize(record.getMateAlignmentStart().wrapping_sub(start));
            }
            let mut flags = base_flags;
            if *strand != "+" {
                flags |= SAMFlag::READ_REVERSE_STRAND.intValue();
            }
            if !record.getSupplementaryAlignmentFlag() || index != 0 {
                flags |= SAMFlag::SUPPLEMENTARY_ALIGNMENT.intValue();
            }
            other.setFlags(flags);
            other.setCigar(decode_cigar(cigar)?);
            other.setMappingQuality(sa_integer(record, part, "MAPQ", mapq)?);
            if *nm != "*" {
                other.setAttribute(
                    SAMTag::NM,
                    Value::Integer(sa_integer(record, part, "NM", nm)?),
                )?;
            }
            if other.getReadNegativeStrandFlag() != record.getReadNegativeStrandFlag() {
                other.reverseComplementInPlace(true)?;
            }
            alignments.push(other);
        }
        Ok(alignments)
    }

    /// The deprecated upstream method returns the incompatibility test.
    #[deprecated(note = "Use isReferenceSequenceIncompatibleWithBAI")]
    pub fn isReferenceSequenceCompatibleWithBAI(sequence: &SAMSequenceRecord) -> bool {
        Self::isReferenceSequenceIncompatibleWithBAI(sequence)
    }
    pub fn isReferenceSequenceIncompatibleWithBAI(sequence: &SAMSequenceRecord) -> bool {
        sequence.getSequenceLength() > GenomicIndexUtil::BIN_GENOMIC_SPAN
    }

    pub fn calculateOATagValue(record: &SAMRecord) -> Result<String> {
        let reference = record.getReferenceName();
        if reference.contains(',') {
            return Err(Failure::sam(format!(
                "Reference name for record {} contains a comma character.",
                record.tryGetReadName()?.unwrap_or("null")
            )));
        }
        if record.getReadUnmappedFlag() {
            let strand = if record.getReadNegativeStrandFlag() {
                '-'
            } else {
                '+'
            };
            let mapq = record.getMappingQuality();
            return Ok(format!("*,0,{strand},*,{mapq},"));
        }
        let start = record.getAlignmentStart();
        let strand = if record.getReadNegativeStrandFlag() {
            '-'
        } else {
            '+'
        };
        // OA reads the CIGAR before attempting to decode the optional tags.
        let cigar = record.tryGetCigarString()?.unwrap_or("null");
        let mapq = record.getMappingQuality();
        let nm = match record.getAttribute(SAMTag::NM)? {
            None => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(Value::Character(ch)) => String::from_utf16_lossy(&[*ch]),
            Some(value @ Value::Float(_)) => {
                let tag = TextTagCodec::new()
                    .encode("NM", value)
                    .map_err(Failure::invalid)?;
                tag.strip_prefix("NM:f:").unwrap_or(&tag).to_owned()
            }
            // A malformed array-valued NM has no stable JVM identity suffix.
            Some(value) => value
                .asInteger()
                .map_or_else(|| value.className().to_owned(), |n| n.to_string()),
        };
        Ok(format!("{reference},{start},{strand},{cigar},{mapq},{nm}"))
    }
}

fn decode_cigar(text: &str) -> Result<Cigar> {
    TextCigarCodec::decode(text).map_err(|message| {
        if message.starts_with("Index ") {
            SAMRecordError::Index(message).into()
        } else {
            Failure::invalid(message)
        }
    })
}
fn require_mate_cigar(record: &SAMRecord, method: &str) -> Result<Cigar> {
    if record.getMateUnmappedFlag()? {
        return Err(SAMAttributeError::Runtime(format!(
            "{method} called on an unmapped mate: {}",
            record.toString()?
        ))
        .into());
    }
    if let Some(cigar) = SAMUtils::getMateCigar(record)? {
        return Ok(cigar);
    }
    let separator = if method == "getMateAlignmentEnd" {
        ""
    } else {
        " "
    };
    Err(Failure::sam(format!(
        "Mate CIGAR (Tag MC) not found:{separator}{}",
        record.toString()?
    )))
}
fn clip(record: &mut SAMRecord, amount: i32) -> Result<()> {
    if record.getMateAlignmentStart() <= record.getAlignmentStart() {
        record.setReadUnmappedFlag(true);
        return Ok(());
    }
    let mut from = record.getReadLength().wrapping_sub(amount).wrapping_add(1);
    let cigar = record.getCigar()?;
    let last = cigar
        .getCigarElement(record.getCigarLength()? - 1)
        .map_err(SAMRecordError::Index)?;
    if last.getOperator() == Op::S {
        from = from.wrapping_sub(last.getLength());
    }
    let elements = CigarUtil::softClipEndOfRead(from, cigar.getCigarElements()).map_err(|msg| {
        if msg.starts_with("Unexpected non-0") {
            Failure::sam(msg)
        } else {
            Failure::invalid(msg)
        }
    })?;
    record.setCigar(Cigar::fromCigarElements(elements));
    Ok(())
}

#[derive(Debug)]
struct InvalidInteger(String);
impl fmt::Display for InvalidInteger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "For input string: \"{}\"", self.0)
    }
}
impl Error for InvalidInteger {}
fn sa_integer(record: &SAMRecord, part: &str, field: &str, text: &str) -> Result<i32> {
    match text.parse() {
        Ok(n) => Ok(n),
        Err(_) => Err(Failure::Sam(SAMException::withMessageAndCause(
            format!("bad {field} in {part}. Record: {}", record.toString()?),
            InvalidInteger(text.to_owned()),
        ))),
    }
}

// The CRAM SAM-header container contains a length-prefixed SAM text block.
// CRAM 3 can include an additional padding block. CRAM 2.1 files can
// understate the container length, so use the block's own size there.
fn read_cram_header(input: &mut impl CramInput, name: &str) -> Result<SAMFileHeader> {
    let version = CramIO::readCramHeader(input)?.getCRAMVersion();
    let container = ContainerHeader::fromInputStream(&version, input)?;
    let block = if version.compatibleWith(&CramVersions::CRAM_v3) {
        let length = checked_length(container.getContainerBlocksByteSize())?;
        let mut bytes = Vec::new();
        while bytes.len() < length {
            let offset = bytes.len();
            let n = (length - offset).min(65536);
            bytes.resize(offset + n, 0);
            InputStreamUtils::readFullyRange(input, &mut bytes[offset..], 0, n as i32)?;
        }
        Block::read(&version, &mut bytes.as_slice())?
    } else {
        Block::read(&version, input)?
    };
    GzipCodec::takeShortMember();
    let content = block.getUncompressedContent(&mut CompressorCache::new())?;
    Container::warn_about_short_data(Some(name));
    let eof = || io::Error::new(io::ErrorKind::UnexpectedEof, "java.io.EOFException");
    let prefix: [u8; 4] = content
        .get(..4)
        .ok_or_else(eof)?
        .try_into()
        .map_err(|_| eof())?;
    let n = checked_length(i32::from_le_bytes(prefix))?;
    let text = content.get(4..4 + n).ok_or_else(eof)?;
    let mut reader = BufferedLineReader::new(text);
    Ok(SAMTextHeaderCodec::new()
        .decode(&mut reader, None)
        .map_err(SamReaderError::from)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualities_of_a_text_are_those_of_its_characters() {
        let bytes = (0..=255u8).map(|b| format!("I{}!", char::from(b)));
        let others = ["", "!~", "I \u{1d11e}", "\u{1d11e} ", "~\u{4e00}\u{e9}"];
        for text in bytes.chain(others.map(str::to_owned)) {
            let expected: Result<Vec<u8>> = text
                .encode_utf16()
                .map(|unit| character(unit).map(|score| score as u8))
                .collect();
            let actual = SAMUtils::fastqToPhred(text.as_str());
            match (actual, expected) {
                (Ok(actual), Ok(expected)) => assert_eq!(actual, Some(expected), "{text:?}"),
                (Err(actual), Err(expected)) => {
                    assert_eq!(actual.to_string(), expected.to_string(), "{text:?}");
                }
                (actual, _) => panic!("{text:?} {actual:?}"),
            }
        }
        assert!(SAMUtils::fastqToPhred(None).unwrap().is_none());
    }
}
