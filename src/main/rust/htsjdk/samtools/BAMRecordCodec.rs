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

//! BAM record framing for streams positioned immediately after the header.
//! All fields are little-endian. No container or BGZF framing is added here.
//! Use encode for a SAMRecord or encodeBAM to retain unmodified BAM bytes.
#![allow(non_snake_case)]

use super::{
    cram::io::CramInput,
    util::{
        AsyncBlockCompressedInputStream, BinaryCodec, BlockCompressedInputStream,
        RuntimeEOFException, SortingCollectionCodec,
    },
    BAMFileConstants, BAMRecord, BAMRecordError, BinaryCigarCodec, BinaryTagCodec, Cigar,
    CigarElement, CigarOperator, DefaultSAMRecordFactory, GenomicIndexUtil, SAMFileHeader,
    SAMRecord, SAMRecordError, SAMRecordFactory, SAMTag, SAMTagValue, ValidationStringency,
};
use std::{
    io::{self, Read, Write},
    sync::Arc,
};

type Result<T> = std::result::Result<T, BAMRecordError>;

const FIXED: usize = BAMFileConstants::FIXED_BLOCK_SIZE as usize;
type Frame<'a> = (&'a [u8; FIXED], &'a [u8]);

fn frame(bytes: &[u8]) -> Option<(usize, Frame<'_>)> {
    let (prefix, body) = bytes.split_first_chunk::<4>()?;
    let length = usize::try_from(i32::from_le_bytes(*prefix)).ok()?;
    let fields = body.get(..length)?.split_first_chunk::<FIXED>()?;
    Some((4 + length, fields))
}

pub struct BAMRecordCodec<'stream> {
    header: Option<Arc<SAMFileHeader>>,
    factory: Arc<dyn SAMRecordFactory + Send + Sync>,
    binary: BinaryCodec<'stream>,
    warned: bool,
}

/// The factory and header are shared. A clone starts without an input or output.
impl Clone for BAMRecordCodec<'_> {
    fn clone(&self) -> Self {
        Self::withFactory(self.header.clone(), self.factory.clone())
    }
}

impl<'stream> BAMRecordCodec<'stream> {
    pub fn new(header: impl Into<Option<Arc<SAMFileHeader>>>) -> Self {
        Self::withFactory(header, Arc::new(DefaultSAMRecordFactory::new()))
    }
    pub fn withFactory(
        header: impl Into<Option<Arc<SAMFileHeader>>>,
        factory: Arc<dyn SAMRecordFactory + Send + Sync>,
    ) -> Self {
        Self {
            header: header.into(),
            factory,
            binary: BinaryCodec::new(),
            warned: false,
        }
    }
    pub fn setOutputStream(&mut self, output: impl Write + 'stream) {
        self.binary.setOutputStream(output);
    }
    pub fn setOutputStreamWithFilename(
        &mut self,
        output: impl Write + 'stream,
        filename: Option<&str>,
    ) {
        self.setOutputStream(output);
        self.binary.setOutputFileName(filename);
    }
    pub fn setInputStream(&mut self, input: impl Read + 'stream) {
        self.binary.setInputStream(input);
    }
    pub fn setInputStreamWithFilename(
        &mut self,
        input: impl Read + 'stream,
        filename: Option<&str>,
    ) {
        self.setInputStream(input);
        self.binary.setInputFileName(filename);
    }
    pub fn decode(&mut self) -> Result<Option<BAMRecord>> {
        Self::read(&mut self.binary, self.header.clone(), self.factory.as_ref())
    }
    /// Borrow a stream for one record without replacing the installed input.
    pub fn decodeFrom(&self, stream: impl Read) -> Result<Option<BAMRecord>> {
        self.decodeFromWithFilename(stream, None)
    }
    pub(super) fn decodeFromWithFilename(
        &self,
        stream: impl Read,
        filename: Option<&str>,
    ) -> Result<Option<BAMRecord>> {
        let mut binary = BinaryCodec::fromInputStream(stream);
        binary.setInputFileName(filename);
        Self::read(&mut binary, self.header.clone(), self.factory.as_ref())
    }
    /// HTSJDK fills each field across BGZF members. A short read can
    /// consume the empty terminator before the codec retries.
    pub(super) fn decodeFromCramInput(
        &self,
        stream: impl CramInput,
        filename: Option<&str>,
    ) -> Result<Option<BAMRecord>> {
        let mut binary = BinaryCodec::fromCramInput(stream);
        binary.setInputFileName(filename);
        Self::read(&mut binary, self.header.clone(), self.factory.as_ref())
    }
    /// Decode directly only when the full frame already resides in one
    /// synchronous BGZF buffer. For an invalid length, a split frame or EOF
    /// the original codec still performs every read and reports its filename.
    pub(super) fn decodeFromBGZF(
        &self,
        stream: &mut BlockCompressedInputStream<'_>,
        filename: Option<&str>,
    ) -> Result<Option<BAMRecord>> {
        match stream.takeBuffered(frame) {
            Some(fields) => self.decodeFrame(fields),
            None => self.decodeFromCramInput(stream, filename),
        }
    }
    /// Inspect only the foreground member. A miss leaves both the cursor
    /// and the worker queue alone until the ordinary field reads need data.
    pub(super) fn decodeFromAsyncBGZF(
        &self,
        stream: &mut AsyncBlockCompressedInputStream,
        filename: Option<&str>,
    ) -> Result<Option<BAMRecord>> {
        match stream.takeBuffered(frame) {
            Some(fields) => self.decodeFrame(fields),
            None => self.decodeFromCramInput(stream, filename),
        }
    }

    fn decodeFrame(&self, (fixed, variable): Frame<'_>) -> Result<Option<BAMRecord>> {
        // The stream now points past the variable block, including when
        // the factory rejects a reference index or returns another error.
        let int =
            |i: usize| i32::from_le_bytes([fixed[i], fixed[i + 1], fixed[i + 2], fixed[i + 3]]);
        let ushort = |i: usize| i32::from(u16::from_le_bytes([fixed[i], fixed[i + 1]]));
        self.factory
            .createBAMRecord(
                self.header.clone(),
                int(0),
                int(4).wrapping_add(1),
                i16::from(fixed[8]),
                i16::from(fixed[9]),
                ushort(10),
                ushort(12),
                ushort(14),
                int(16),
                int(20),
                int(24).wrapping_add(1),
                int(28),
                variable.to_vec(),
            )
            .map(Some)
    }
    fn read(
        binary: &mut BinaryCodec<'_>,
        header: Option<Arc<SAMFileHeader>>,
        factory: &dyn SAMRecordFactory,
    ) -> Result<Option<BAMRecord>> {
        let length = match binary.readInt() {
            Ok(v) => v,
            // HTSJDK treats even a partial length prefix as end of stream.
            Err(e)
                if e.get_ref()
                    .is_some_and(|inner| inner.is::<RuntimeEOFException>()) =>
            {
                return Ok(None)
            }
            Err(e) => return Err(e.into()),
        };
        if length < BAMFileConstants::FIXED_BLOCK_SIZE {
            return Err(SAMRecordError::Format(format!("Invalid record length: {length}")).into());
        }
        let reference = binary.readInt()?;
        let start = binary.readInt()?.wrapping_add(1);
        let name_len = binary.readUByte()?;
        let quality = binary.readUByte()?;
        let bin = binary.readUShort()?;
        let cigar_len = binary.readUShort()?;
        let flags = binary.readUShort()?;
        let read_len = binary.readInt()?;
        let mate = binary.readInt()?;
        let mate_start = binary.readInt()?.wrapping_add(1);
        let insert_size = binary.readInt()?;
        let variable = Self::readVariable(
            binary,
            (length - BAMFileConstants::FIXED_BLOCK_SIZE) as usize,
        )?;
        factory
            .createBAMRecord(
                header,
                reference,
                start,
                name_len,
                quality,
                bin,
                cigar_len,
                flags,
                read_len,
                mate,
                mate_start,
                insert_size,
                variable,
            )
            .map(Some)
    }
    /// For very large size declarations, grow the buffer as input arrives.
    /// A short corrupt frame cannot force a multi-gigabyte allocation.
    fn readVariable(binary: &mut BinaryCodec<'_>, length: usize) -> Result<Vec<u8>> {
        const STEP: usize = 1024 * 1024;
        let mut data = vec![0; length.min(STEP)];
        if length <= STEP {
            binary.readBytes(&mut data)?;
            return Ok(data);
        }
        let mut received = 0;
        while received < length {
            if received == data.len() {
                let chunk = (length - received).min(STEP);
                data.try_reserve(chunk).map_err(io::Error::other)?;
                data.resize(received + chunk, 0);
            }
            let remaining = data.len() - received;
            let count = binary.readBytesOrFewer(&mut data, received as i32, remaining as i32)?;
            if count <= 0 {
                let input = binary.getInputFileName().map_or_else(
                    || "streamed file (filename not available)".to_owned(),
                    |name| format!("file: {name}"),
                );
                let message=format!("Premature EOF. Expected {length} but only received {received}; BinaryCodec in readmode; {input}");
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    RuntimeEOFException::withMessage(message),
                )
                .into());
            }
            received += count as usize;
        }
        Ok(data)
    }
    pub fn makeSentinelCigar(cigar: &Cigar) -> Result<Cigar> {
        let read = cigar.getReadLength();
        let span = cigar.getReferenceLength();
        if read > BAMRecord::MAX_CIGAR_ELEMENT_LENGTH {
            return Err(SAMRecordError::IllegalArgument(format!(
                "Cannot encode (to BAM) a record with more than {} cigar operations and a read-length greater than {}.",
                BAMRecord::MAX_CIGAR_OPERATORS,BAMRecord::MAX_CIGAR_ELEMENT_LENGTH)).into());
        }
        if span > BAMRecord::MAX_CIGAR_ELEMENT_LENGTH {
            return Err(SAMRecordError::IllegalArgument(format!(
                "Cannot encode (to BAM) a record that has than {} cigar operations and spans more than {} bases on the reference.",
                BAMRecord::MAX_CIGAR_OPERATORS,BAMRecord::MAX_CIGAR_ELEMENT_LENGTH)).into());
        }
        Ok(Cigar::fromCigarElements(vec![
            CigarElement::new(read, CigarOperator::S).map_err(SAMRecordError::IllegalArgument)?,
            CigarElement::new(span, CigarOperator::N).map_err(SAMRecordError::IllegalArgument)?,
        ]))
    }
    pub fn encode(&mut self, alignment: &mut SAMRecord) -> Result<()> {
        Self::writeSAM(&mut self.binary, &mut self.warned, alignment)
    }
    pub fn encodeBAM(&mut self, alignment: &mut BAMRecord) -> Result<()> {
        Self::writeBAM(&mut self.binary, &mut self.warned, alignment)
    }
    pub fn encodeTo(&mut self, alignment: &mut SAMRecord, stream: impl Write) -> Result<()> {
        Self::writeSAM(
            &mut BinaryCodec::fromOutputStream(stream),
            &mut self.warned,
            alignment,
        )
    }
    pub fn encodeBAMTo(&mut self, alignment: &mut BAMRecord, stream: impl Write) -> Result<()> {
        Self::writeBAM(
            &mut BinaryCodec::fromOutputStream(stream),
            &mut self.warned,
            alignment,
        )
    }
    fn writeBAM(
        binary: &mut BinaryCodec<'_>,
        warned: &mut bool,
        alignment: &mut BAMRecord,
    ) -> Result<()> {
        let count = alignment.getCigar()?.numCigarElements();
        if count <= BAMRecord::MAX_CIGAR_OPERATORS {
            if let Some(data) = alignment.getVariableBinaryRepresentation() {
                let size = alignment.getAttributesBinarySize();
                if size >= 0 {
                    let name_len = alignment.getReadNameLength()?;
                    let block_size =
                        Self::blockSize(name_len, count, alignment.getReadLength(), size)?;
                    Self::writeFixed(
                        binary,
                        warned,
                        alignment.encodingFields(),
                        block_size,
                        name_len,
                        count,
                        alignment.getReadLength(),
                    )?;
                    binary.writeBytes(data)?;
                    return Ok(());
                }
                // A negative attribute size is impossible on a valid frame.
                // Defer the error to the field decoder for a precise diagnostic.
                return Err(SAMRecordError::Format(
                    "BAM variable fields exceed record length".into(),
                )
                .into());
            }
        }
        Self::writeSAM(binary, warned, alignment.decodedForEncoding()?)
    }
    fn writeSAM(
        binary: &mut BinaryCodec<'_>,
        warned: &mut bool,
        alignment: &mut SAMRecord,
    ) -> Result<()> {
        let cigar = alignment.getCigar()?;
        if cigar.numCigarElements() <= BAMRecord::MAX_CIGAR_OPERATORS {
            return Self::writeDecoded(binary, warned, alignment, cigar);
        }
        // A failed long-CIGAR write leaves the temporary CG attribute
        // installed. The original removes it only after a successful write.
        let words = BinaryCigarCodec::encode(cigar);
        alignment.setAttribute(SAMTag::CG, SAMTagValue::from(words))?;
        let sentinel = Self::makeSentinelCigar(alignment.getCigar()?)?;
        Self::writeDecoded(binary, warned, alignment, &sentinel)?;
        alignment.setAttribute(SAMTag::CG, None)?;
        Ok(())
    }
    fn blockSize(name_len: i32, count: i32, read_len: i32, tag_len: i32) -> Result<i32> {
        let n = i64::from(BAMFileConstants::FIXED_BLOCK_SIZE)
            + i64::from(name_len)
            + 1
            + i64::from(count) * i64::from(BAMRecord::CIGAR_SIZE_MULTIPLIER)
            + (i64::from(read_len) + 1) / 2
            + i64::from(read_len)
            + i64::from(tag_len);
        i32::try_from(n)
            .map_err(|_| SAMRecordError::Format(format!("Invalid record length: {n}")).into())
    }
    fn writeFixed(
        binary: &mut BinaryCodec<'_>,
        warned: &mut bool,
        alignment: &SAMRecord,
        block_size: i32,
        name_len: i32,
        count: i32,
        read_len: i32,
    ) -> Result<()> {
        let mut bin = 0;
        if alignment.getAlignmentStart() != SAMRecord::NO_ALIGNMENT_START {
            let too_large = alignment
                .getHeader()
                .and_then(|h| h.getSequence(alignment.getReferenceName()))
                .is_some_and(|s| s.getSequenceLength() > GenomicIndexUtil::BIN_GENOMIC_SPAN);
            if !too_large {
                bin = alignment.computeIndexingBin()?;
            } else if !*warned
                && alignment.getValidationStringency() != ValidationStringency::SILENT
            {
                eprintln!("Reference length is too large for BAM bin field.");
                eprintln!(
                    "Reads on references longer than {}bp will have bin set to 0.",
                    GenomicIndexUtil::BIN_GENOMIC_SPAN
                );
                *warned = true;
            }
        }
        binary.writeInt(block_size)?;
        binary.writeInt(alignment.getReferenceIndex()?)?;
        binary.writeInt(alignment.getAlignmentStart().wrapping_sub(1))?;
        binary.writeUByte(name_len.wrapping_add(1) as i16)?;
        binary.writeUByte(alignment.getMappingQuality() as i16)?;
        binary.writeUShort(bin)?;
        binary.writeUShort(count)?;
        binary.writeUShort(alignment.getFlags())?;
        binary.writeInt(read_len)?;
        binary.writeInt(alignment.getMateReferenceIndex()?)?;
        binary.writeInt(alignment.getMateAlignmentStart().wrapping_sub(1))?;
        binary.writeInt(alignment.getInferredInsertSize())?;
        Ok(())
    }
    fn writeDecoded(
        binary: &mut BinaryCodec<'_>,
        warned: &mut bool,
        alignment: &SAMRecord,
        cigar: &Cigar,
    ) -> Result<()> {
        let read_len = alignment.getReadLength();
        let name_len = alignment.getReadNameLength()?;
        let count = cigar.numCigarElements();
        if let Some(data) = alignment.getVariableBinaryRepresentation() {
            let block_size = Self::blockSize(
                name_len,
                count,
                read_len,
                alignment.getAttributesBinarySize(),
            )?;
            Self::writeFixed(
                binary, warned, alignment, block_size, name_len, count, read_len,
            )?;
            binary.writeBytes(data)?;
            return Ok(());
        }
        let mut tag_len = 0_i32;
        if let Some(head) = alignment.tryGetBinaryAttributes()? {
            for tag in head.iter() {
                tag_len = tag_len
                    .checked_add(BinaryTagCodec::getTagSize(tag.value())?)
                    .ok_or_else(|| {
                        SAMRecordError::Format("BAM attributes exceed record length".into())
                    })?;
            }
        }
        let block_size = Self::blockSize(name_len, count, read_len, tag_len)?;
        Self::writeFixed(
            binary, warned, alignment, block_size, name_len, count, read_len,
        )?;
        let name = alignment
            .getReadName()
            .ok_or_else(|| SAMRecordError::NullPointer("Read name is null".into()))?;
        let qualities=alignment.getBaseQualities().ok_or_else(||SAMRecordError::NullPointer(
            "Cannot read the array length because the return value of \"htsjdk.samtools.SAMRecord.getBaseQualities()\" is null".into()))?;
        if !qualities.is_empty() && qualities.len() != read_len as usize {
            return Err(BAMRecordError::Runtime(format!("Mismatch between read length and quals length writing read {name}; read length: {read_len}; quals length: {}",qualities.len())));
        }
        binary.writeString(name, false, true)?;
        for word in BinaryCigarCodec::encode(cigar) {
            binary.writeInt(word)?;
        }
        let bases = alignment.getReadBases().ok_or_else(|| {
            SAMRecordError::NullPointer(
                "Cannot read the array length because \"readBases\" is null".into(),
            )
        })?;
        let packed = pack_bases(bases, name)?;
        binary.writeBytes(&packed)?;
        if qualities.is_empty() {
            binary.writeBytes(&vec![0xff; read_len as usize])?;
        } else {
            binary.writeBytes(qualities)?;
        }
        if let Some(head) = alignment.tryGetBinaryAttributes()? {
            let mut tags = BinaryTagCodec::new(binary);
            for tag in head.iter() {
                tags.writeTag(tag.tag(), tag.value(), tag.isUnsignedArray())?;
            }
        }
        Ok(())
    }
}

const CODE: [u8; 256] = {
    let mut code = [0xff; 256];
    let mut i = 0;
    while i < BAMRecord::BASES.len() {
        let b = BAMRecord::BASES[i];
        code[b as usize] = i as u8;
        code[b.to_ascii_lowercase() as usize] = i as u8;
        i += 1;
    }
    code[b'.' as usize] = 15;
    code
};

fn pack_bases(bases: &[u8], name: &str) -> Result<Vec<u8>> {
    let mut packed = Vec::with_capacity(bases.len().div_ceil(2));
    for pair in bases.chunks(2) {
        let hi = CODE[pair[0] as usize];
        let lo = pair.get(1).map_or(0, |&b| CODE[b as usize]);
        if hi == 0xff || lo == 0xff {
            let (side, b) = if hi == 0xff {
                ("High", pair[0])
            } else {
                ("Low", pair[1])
            };
            let ch = char::from_u32(b as i8 as u16 as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
            return Err(SAMRecordError::IllegalState(format!(
                "Bad base passed to charToCompressedBase{side}: {ch}({}) in read: {name}",
                b as i8
            ))
            .into());
        }
        packed.push((hi << 4) | lo);
    }
    Ok(packed)
}

impl SortingCollectionCodec<SAMRecord> for BAMRecordCodec<'_> {
    fn encode(&mut self, value: &SAMRecord, stream: &mut dyn Write) -> io::Result<()> {
        let cigar = value.getCigar().map_err(io::Error::other)?;
        if cigar.numCigarElements() > BAMRecord::MAX_CIGAR_OPERATORS {
            return self
                .encodeTo(&mut value.clone(), stream)
                .map_err(io::Error::other);
        }
        Self::writeDecoded(
            &mut BinaryCodec::fromOutputStream(stream),
            &mut self.warned,
            value,
            cigar,
        )
        .map_err(io::Error::other)
    }
    fn decode(&mut self, stream: &mut dyn Read) -> io::Result<Option<SAMRecord>> {
        self.decodeFrom(stream)
            .and_then(|v| v.map(BAMRecord::intoSpillRecord).transpose())
            .map_err(io::Error::other)
    }
}

#[cfg(test)]
mod frame_tests {
    use super::*;
    use crate::htsjdk::samtools::util::BlockCompressedOutputStream;

    #[test]
    fn prefix_and_fixed_fields_must_be_complete() {
        let mut bytes = [0; 4 + FIXED + 1];
        for length in [-1, 0, 1, 31, 32, 33] {
            bytes[..4].copy_from_slice(&i32::to_le_bytes(length));
            for end in 0..=bytes.len() {
                let parsed = frame(&bytes[..end]).map(|(used, (_, rest))| (used, rest.len()));
                let expected = match (length, end) {
                    (32, 36..) => Some((36, 0)),
                    (33, 37..) => Some((37, 1)),
                    _ => None,
                };
                assert_eq!(parsed, expected, "length {length}, buffered {end}");
            }
        }
    }

    #[test]
    fn fallback_and_factory_errors_consume_the_same_bytes_as_field_reads() {
        let codec = BAMRecordCodec::new(Arc::new(SAMFileHeader::new()));
        let read = |raw: &[u8], buffered| {
            let mut data = Vec::new();
            {
                let mut writer = BlockCompressedOutputStream::new(&mut data, None).unwrap();
                writer.write_all(raw).unwrap();
                writer.close().unwrap();
            }
            let mut input = AsyncBlockCompressedInputStream::new(io::Cursor::new(data));
            assert_eq!(input.available().unwrap() as usize, raw.len());
            let result = if buffered {
                codec.decodeFromAsyncBGZF(&mut input, Some("test.bam"))
            } else {
                codec.decodeFromCramInput(&mut input, Some("test.bam"))
            };
            (
                result.map(|r| r.is_some()).map_err(|e| e.to_string()),
                input.getFilePointer(),
            )
        };
        let mut raw = [0; 4 + FIXED + 1];
        raw[..4].copy_from_slice(&33_i32.to_le_bytes());
        // Neither reference is in the empty dictionary. The variable byte
        // must already be consumed when the first index fails.
        raw[4..8].copy_from_slice(&3_i32.to_le_bytes());
        raw[24..28].copy_from_slice(&4_i32.to_le_bytes());
        for end in [0, 1, 3, 4, 5, 35, 36, 37] {
            let slow = read(&raw[..end], false);
            assert_eq!(read(&raw[..end], true), slow);
            if end < 4 {
                assert_eq!(slow.0, Ok(false));
            } else if end == raw.len() {
                assert!(slow.0.unwrap_err().contains("'3'"));
                assert_ne!(slow.1, 0);
            } else {
                assert!(slow.0.is_err());
            }
        }
        for length in [-1, 0, 1, 31] {
            raw[..4].copy_from_slice(&i32::to_le_bytes(length));
            assert_eq!(read(&raw, true), read(&raw, false));
            assert_eq!(read(&raw, true).1, 4);
        }
    }
}
