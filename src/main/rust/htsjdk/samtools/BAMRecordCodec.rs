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
        heap_limit, BinaryCodec, BlockCompressedInputStream, Log, RuntimeEOFException,
        SortingCollectionCodec,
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

pub struct BAMRecordCodec<'stream> {
    header: Option<Arc<SAMFileHeader>>,
    factory: Arc<dyn SAMRecordFactory + Send + Sync>,
    binary: BinaryCodec<'stream>,
    warned: bool,
    pub(super) output_reserve: usize,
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
            output_reserve: 0,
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
    /// `limit`: see `warn_about_end`.
    // Equivalence: EQH-VALIDATION-BATCHES
    pub(super) fn decodeFromBGZF(
        &self,
        stream: &mut BlockCompressedInputStream<'_>,
        filename: Option<&str>,
        limit: Option<i64>,
        deferred_end: Option<&mut Option<bool>>,
    ) -> Result<Option<BAMRecord>> {
        const FIXED: usize = BAMFileConstants::FIXED_BLOCK_SIZE as usize;
        let frame = stream.takeBuffered(|bytes| {
            let (prefix, body) = bytes.split_first_chunk::<4>()?;
            let length = usize::try_from(i32::from_le_bytes(*prefix)).ok()?;
            let fields = body.get(..length)?.split_first_chunk::<FIXED>()?;
            Some((4 + length, fields))
        });
        let Some((fixed, variable)) = frame else {
            let left = stream.buffered();
            let record = self.decodeFromCramInput(&mut *stream, filename)?;
            if record.is_none() {
                // See EQH-VALIDATION-BATCHES
                if let Some(end) = deferred_end {
                    *end = Some(left > 0);
                } else {
                    stream.warn_about_end(None, left > 0, limit);
                }
            }
            // The Java iterator asks for the position behind each record. The
            // fast path above never sees a member of more than 64 KiB.
            stream
                .tryFilePointer()
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            return Ok(record);
        };
        self.decode_fields(fixed, variable).map(Some)
    }
    pub(super) fn checked_frame(bytes: &[u8]) -> Option<(&[u8; 32], &[u8], &[u8])> {
        let (len, body) = bytes.split_first_chunk::<4>()?;
        let (frame, rest) =
            body.split_at_checked(usize::try_from(i32::from_le_bytes(*len)).ok()?)?;
        let (fixed, variable) = frame.split_first_chunk::<32>()?;
        Some((fixed, variable, rest))
    }
    // In line in the loop of the iterator, although ValidationBatch calls it too.
    // As calls, this and `validateFields` made QualityScoreDistribution 1 to 2 % slower.
    #[inline(always)]
    pub(super) fn decode_fields(&self, fixed: &[u8; 32], variable: &[u8]) -> Result<BAMRecord> {
        let mut bytes = Vec::with_capacity(variable.len() + self.output_reserve);
        bytes.extend_from_slice(variable);
        Self::from_fixed(self.factory.as_ref(), self.header.clone(), fixed, bytes)
    }

    // Equivalence: EQH-BAM-METRIC-BATCH, EQH-SPARSE-BAM
    /// `decode_fields` with the default factory, see `SAMRecord::for_bam_after`.
    pub(super) fn decode_after(
        last: Option<Box<SAMRecord>>,
        header: &Arc<SAMFileHeader>,
        fixed: &[u8; 32],
        variable: &[u8],
    ) -> Result<BAMRecord> {
        let int =
            |i: usize| i32::from_le_bytes([fixed[i], fixed[i + 1], fixed[i + 2], fixed[i + 3]]);
        let ushort = |i: usize| i32::from(u16::from_le_bytes([fixed[i], fixed[i + 1]]));
        let record = SAMRecord::for_bam_after(last, header, int(0), int(20))?;
        Ok(BAMRecord::with_fields(
            record,
            int(4).wrapping_add(1),
            i16::from(fixed[8]),
            i16::from(fixed[9]),
            ushort(12),
            ushort(14),
            int(16),
            int(24).wrapping_add(1),
            int(28),
            variable.to_vec(),
        ))
    }

    fn from_fixed(
        factory: &dyn SAMRecordFactory,
        header: Option<Arc<SAMFileHeader>>,
        fixed: &[u8; 32],
        variable: Vec<u8>,
    ) -> Result<BAMRecord> {
        // The stream now points past the variable block, including when
        // the factory rejects a reference index or returns another error.
        let int =
            |i: usize| i32::from_le_bytes([fixed[i], fixed[i + 1], fixed[i + 2], fixed[i + 3]]);
        let ushort = |i: usize| i32::from(u16::from_le_bytes([fixed[i], fixed[i + 1]]));
        factory.createBAMRecord(
            header,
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
            variable,
        )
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
        heap_limit::check(length)?;
        let mut data = vec![0; length.min(STEP)];
        if length <= STEP {
            binary.readBytes(&mut data)?;
            return Ok(data);
        }
        let mut received = 0;
        while received < length {
            if received == data.len() {
                let chunk = (length - received).min(STEP);
                data.try_reserve(chunk)
                    .map_err(|_| heap_limit::exhausted())?;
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
    pub(super) fn encode_borrowed(
        &mut self,
        alignment: &mut SAMRecord,
        output: &mut dyn Write,
    ) -> Result<()> {
        Self::writeSAM(
            &mut BinaryCodec::borrowed_writer(output),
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
    // For the runs of a sort, which only borrow the record. `warned` belongs to the codec of
    // the sort, as in HTSJDK: it warns once.
    pub(super) fn encode_spill(
        value: &SAMRecord,
        stream: &mut dyn Write,
        warned: &mut bool,
    ) -> io::Result<()> {
        Self::write_borrowed(&mut BinaryCodec::fromOutputStream(stream), value, warned)
    }

    /// Write a private mate-sort frame. The destination is always an
    /// internal temporary stream, so the validated 36-byte length and
    /// fixed fields can be submitted together without a boxed writer.
    ///
    /// `warned` is where the codec of the sort keeps that it has warned about a reference that is
    /// too long. With the header instead, each record can repeat this warning.
    pub fn encode_mate_spill(
        value: &SAMRecord,
        stream: &mut dyn Write,
        warned: impl SpillWarning,
    ) -> io::Result<()> {
        warned.with(|warned| {
            Self::write_borrowed(&mut BinaryCodec::borrowed_writer(stream), value, warned)
        })
    }

    fn write_borrowed(
        binary: &mut BinaryCodec<'_>,
        value: &SAMRecord,
        warned: &mut bool,
    ) -> io::Result<()> {
        let cigar = value.getCigar().map_err(io::Error::other)?;
        if cigar.numCigarElements() > BAMRecord::MAX_CIGAR_OPERATORS {
            Self::writeSAM(binary, warned, &mut value.clone())
        } else {
            Self::writeDecoded(binary, warned, value, cigar)
        }
        .map_err(io::Error::other)
    }

    // Equivalence: EQH-SPILL-POOL
    /// Append the bytes of a sort run for this record, on any thread. Return false, without any
    /// effect, for a record whose encoder does more than that: one with a long CIGAR is copied,
    /// one on a reference that is too long for a bin can print a warning, and one with an error
    /// in store reports it. Its turn comes only after the records before it.
    #[doc(hidden)]
    pub fn encode_ahead(value: &SAMRecord, out: &mut Vec<u8>) -> io::Result<bool> {
        if value.hasPendingError() {
            return Ok(false);
        }
        let cigar = value.getCigar().map_err(io::Error::other)?;
        let warns = || {
            value.getValidationStringency() != ValidationStringency::SILENT
                && Self::has_no_bin(value)
        };
        if cigar.numCigarElements() > BAMRecord::MAX_CIGAR_OPERATORS || warns() {
            return Ok(false);
        }
        Self::writeDecoded(
            &mut BinaryCodec::borrowed_writer(out),
            &mut false,
            value,
            cigar,
        )
        .map_err(io::Error::other)?;
        Ok(true)
    }

    /// The reference of an aligned record is too long for the bins of an index.
    fn has_no_bin(alignment: &SAMRecord) -> bool {
        alignment.getAlignmentStart() != SAMRecord::NO_ALIGNMENT_START
            && alignment
                .getHeader()
                .and_then(|h| h.getSequence(alignment.getReferenceName()))
                .is_some_and(|s| s.getSequenceLength() > GenomicIndexUtil::BIN_GENOMIC_SPAN)
    }

    // Check the length before reading the 32 fixed bytes of a temporary
    // sort record. On a short read, replay the prefix through the ordinary
    // decoder so even truncated fields retain their exact EOF diagnostics.
    fn read_spill_frame(
        stream: &mut dyn Read,
        header: &Arc<SAMFileHeader>,
    ) -> Result<Option<BAMRecord>> {
        let factory = DefaultSAMRecordFactory::new();
        let mut binary = BinaryCodec::borrowed_reader(&mut *stream);
        let length = match binary.readInt() {
            Ok(v) => v,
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
        let mut fixed = [0u8; 32];
        let got = binary.readBytesOrFewer(&mut fixed, 0, 32)?;
        if got != 32 {
            drop(binary);
            let bytes = length.to_le_bytes();
            let replay = bytes
                .as_slice()
                .chain(&fixed[..got.max(0) as usize])
                .chain(stream);
            return Self::read(
                &mut BinaryCodec::fromInputStream(replay),
                Some(header.clone()),
                &factory,
            );
        }
        let variable = Self::readVariable(
            &mut binary,
            (length - BAMFileConstants::FIXED_BLOCK_SIZE) as usize,
        )?;
        Self::from_fixed(&factory, Some(header.clone()), &fixed, variable).map(Some)
    }

    // Equivalence: EQH-SORTED-RUNS
    /// Read a record of a private, header-bound BAM sort run. Like `decode` of HTSJDK, this
    /// decodes no field of variable length. A damaged one fails when something reads it.
    pub fn decode_spill(
        stream: &mut dyn Read,
        header: &Arc<SAMFileHeader>,
    ) -> io::Result<Option<SAMRecord>> {
        Self::read_spill_frame(stream, header)
            .and_then(|v| v.map(BAMRecord::intoReaderRecord).transpose())
            .map_err(io::Error::other)
    }

    /// `decode_spill` for a run that is sorted by name
    pub fn decode_query_spill(
        stream: &mut dyn Read,
        header: &Arc<SAMFileHeader>,
    ) -> io::Result<Option<SAMRecord>> {
        Self::decode_spill(stream, header)
    }

    fn writeBAM(
        binary: &mut BinaryCodec<'_>,
        warned: &mut bool,
        alignment: &mut BAMRecord,
    ) -> Result<()> {
        let count = alignment.getCigar()?.numCigarElements();
        if count <= BAMRecord::MAX_CIGAR_OPERATORS
            && alignment.getVariableBinaryRepresentation().is_some()
        {
            // Only -1 requests a tag walk. A short frame can produce other
            // negative sizes, which HTSJDK still adds to the block length.
            let tag_len = match alignment.getAttributesBinarySize() {
                -1 => Self::tagSize(alignment.getBinaryAttributes()?)?,
                n => n,
            };
            if let Some(data) = alignment.getVariableBinaryRepresentation() {
                let name_len = alignment.getReadNameLength()?;
                let block_size =
                    Self::blockSize(name_len, count, alignment.getReadLength(), tag_len);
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
    /// The sum of HTSJDK in Java's int. With a damaged length of the read the terms can leave its
    /// range, and `tag_len`, the rest of the data, has the same excess with the other sign.
    fn blockSize(name_len: i32, count: i32, read_len: i32, tag_len: i32) -> i32 {
        BAMFileConstants::FIXED_BLOCK_SIZE
            .wrapping_add(name_len)
            .wrapping_add(1)
            .wrapping_add(count.wrapping_mul(i32::from(BAMRecord::CIGAR_SIZE_MULTIPLIER)))
            .wrapping_add(read_len.wrapping_add(1) / 2)
            .wrapping_add(read_len)
            .wrapping_add(tag_len)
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
            if !Self::has_no_bin(alignment) {
                bin = alignment.computeIndexingBin()?;
            } else if !*warned
                && alignment.getValidationStringency() != ValidationStringency::SILENT
            {
                let log = Log::getInstance("BAMRecordCodec");
                log.warn(["Reference length is too large for BAM bin field."]);
                log.warn([format!(
                    "Reads on references longer than {}bp will have bin set to 0.",
                    GenomicIndexUtil::BIN_GENOMIC_SPAN
                )]);
                *warned = true;
            }
        }
        // Batch the fixed BAM fields only for a private BGZF writer or
        // an in-memory record. Keep the original partial-write and checked
        // conversion order for unresolved indices or out-of-range fields.
        if binary.is_record_writer() {
            if let (
                Some((reference, mate)),
                Ok(name),
                Ok(mapq),
                Ok(bin16),
                Ok(count16),
                Ok(flags),
            ) = (
                alignment.resolved_bam_indices(),
                u8::try_from(name_len.wrapping_add(1) as i16),
                u8::try_from(alignment.getMappingQuality() as i16),
                u16::try_from(bin),
                u16::try_from(count),
                u16::try_from(alignment.getFlags()),
            ) {
                let mut fixed = [0u8; 36];
                fixed[0..4].copy_from_slice(&block_size.to_le_bytes());
                fixed[4..8].copy_from_slice(&reference.to_le_bytes());
                fixed[8..12]
                    .copy_from_slice(&alignment.getAlignmentStart().wrapping_sub(1).to_le_bytes());
                fixed[12] = name;
                fixed[13] = mapq;
                fixed[14..16].copy_from_slice(&bin16.to_le_bytes());
                fixed[16..18].copy_from_slice(&count16.to_le_bytes());
                fixed[18..20].copy_from_slice(&flags.to_le_bytes());
                fixed[20..24].copy_from_slice(&read_len.to_le_bytes());
                fixed[24..28].copy_from_slice(&mate.to_le_bytes());
                fixed[28..32].copy_from_slice(
                    &alignment
                        .getMateAlignmentStart()
                        .wrapping_sub(1)
                        .to_le_bytes(),
                );
                fixed[32..36].copy_from_slice(&alignment.getInferredInsertSize().to_le_bytes());
                binary.writeBytes(&fixed)?;
                return Ok(());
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
    fn tagSize(attributes: Option<&super::SAMBinaryTagAndValue>) -> Result<i32> {
        let mut tag_len = 0_i32;
        if let Some(head) = attributes {
            for tag in head.iter() {
                tag_len = tag_len.wrapping_add(BinaryTagCodec::getTagSize(tag.value())?);
            }
        }
        Ok(tag_len)
    }
    // Equivalence: EQH-RECORD-OUTPUT
    fn writeDecoded(
        binary: &mut BinaryCodec<'_>,
        warned: &mut bool,
        alignment: &SAMRecord,
        cigar: &Cigar,
    ) -> Result<()> {
        let read_len = alignment.getReadLength();
        let name_len = alignment.getReadNameLength()?;
        let count = cigar.numCigarElements();
        let mut encoded = None;
        let tag_len = match alignment.getAttributesBinarySize() {
            -1 => {
                encoded = alignment.encoded_tags()?;
                match &encoded {
                    Some(tags) => tags.len() as i32,
                    None => Self::tagSize(alignment.tryGetBinaryAttributes()?)?,
                }
            }
            n => n,
        };
        let block_size = Self::blockSize(name_len, count, read_len, tag_len);
        Self::writeFixed(
            binary, warned, alignment, block_size, name_len, count, read_len,
        )?;
        if let Some(data) = alignment.getVariableBinaryRepresentation() {
            binary.writeBytes(data)?;
            return Ok(());
        }
        let name = alignment
            .tryGetReadName()?
            .ok_or_else(|| SAMRecordError::NullPointer("Read name is null".into()))?;
        let pending = if binary.is_record_writer() {
            alignment.pending_sequence_bytes()
        } else {
            None
        };
        let qualities = if let Some((_, qualities)) = pending {
            qualities
        } else {
            let qualities=alignment.tryGetBaseQualities()?.ok_or_else(||SAMRecordError::NullPointer(
            "Cannot read the array length because the return value of \"htsjdk.samtools.SAMRecord.getBaseQualities()\" is null".into()))?;
            if !qualities.is_empty() && qualities.len() != read_len as usize {
                return Err(BAMRecordError::Runtime(format!("Mismatch between read length and quals length writing read {name}; read length: {read_len}; quals length: {}",qualities.len())));
            }
            qualities
        };
        binary.writeString(name, false, true)?;
        for word in BinaryCigarCodec::words(cigar) {
            binary.writeInt(word)?;
        }
        if let Some((packed, _)) = pending {
            binary.writeBytes(packed)?;
            binary.writeBytes(qualities)?;
        } else {
            let bases = alignment.tryGetReadBases()?.ok_or_else(|| {
                SAMRecordError::NullPointer(
                    "Cannot read the array length because \"readBases\" is null".into(),
                )
            })?;
            // Preserve a single write after checking every base, including
            // the final odd nibble. Only longer records need heap scratch.
            const INLINE_BASES: usize = 256;
            let mut inline = [0u8; INLINE_BASES / 2];
            let mut large;
            let size = bases.len().div_ceil(2);
            let packed = if size <= inline.len() {
                &mut inline[..size]
            } else {
                large = vec![0u8; size];
                large.as_mut_slice()
            };
            pack_bases(bases, name, packed)?;
            binary.writeBytes(packed)?;
            if qualities.is_empty() {
                const MISSING: [u8; INLINE_BASES] = [0xff; INLINE_BASES];
                if let Some(bytes) = MISSING.get(..read_len as usize) {
                    binary.writeBytes(bytes)?;
                } else {
                    binary.writeBytes(&vec![0xff; read_len as usize])?;
                }
            } else {
                binary.writeBytes(qualities)?;
            }
        }
        if let Some(tags) = encoded {
            binary.writeBytes(&tags)?;
        } else if let Some(head) = alignment.tryGetBinaryAttributes()? {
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

fn pack_bases(bases: &[u8], name: &str, packed: &mut [u8]) -> Result<()> {
    debug_assert_eq!(packed.len(), bases.len().div_ceil(2));
    for (dst, pair) in packed.iter_mut().zip(bases.chunks(2)) {
        let hi = CODE[pair[0] as usize];
        let lo = pair.get(1).map_or(0, |&b| CODE[b as usize]);
        if hi == 0xff || lo == 0xff {
            let (side, b) = if hi == 0xff {
                ("High", pair[0])
            } else {
                ("Low", pair[1])
            };
            let ch = char::from_u32(b as i8 as u16 as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
            let cause = format!(
                "Bad base passed to charToCompressedBase{side}: {ch}({})",
                b as i8
            );
            let error = SAMRecordError::IllegalState(format!("{cause} in read: {name}"));
            let cause = SAMRecordError::IllegalArgument(cause);
            return Err(SAMRecordError::Caused(Box::new((error, cause))).into());
        }
        *dst = (hi << 4) | lo;
    }
    Ok(())
}

/// Whether the encoder of a sort run has warned about a reference that is too long for a bin
pub trait SpillWarning {
    #[doc(hidden)]
    fn with<R>(self, encode: impl FnOnce(&mut bool) -> R) -> R;
}
impl SpillWarning for &mut bool {
    fn with<R>(self, encode: impl FnOnce(&mut bool) -> R) -> R {
        encode(self)
    }
}
/// The header of the records. Each call is one of a new codec.
impl SpillWarning for &Arc<SAMFileHeader> {
    fn with<R>(self, encode: impl FnOnce(&mut bool) -> R) -> R {
        encode(&mut false)
    }
}

impl SortingCollectionCodec<SAMRecord> for BAMRecordCodec<'_> {
    fn encode(&mut self, value: &SAMRecord, stream: &mut dyn Write) -> io::Result<()> {
        Self::encode_spill(value, stream, &mut self.warned)
    }
    fn decode(&mut self, stream: &mut dyn Read) -> io::Result<Option<SAMRecord>> {
        self.decodeFrom(stream)
            .and_then(|v| v.map(BAMRecord::intoReaderRecord).transpose())
            .map_err(io::Error::other)
    }
}

#[cfg(test)]
mod opaque_spill_tests {
    use super::*;
    use crate::htsjdk::samtools::SAMSequenceRecord;

    fn frame(name: &[u8], start: i32, cigar: u32, tail: &[u8]) -> Vec<u8> {
        let mut out = vec![0; 36];
        out[8..12].copy_from_slice(&(start - 1).to_le_bytes());
        out[12] = name.len() as u8;
        out[13] = 40;
        out[16] = 1;
        out[20] = 1;
        out[24..32].fill(0xff);
        out.extend(name);
        out.extend(cigar.to_le_bytes());
        out.extend([0x10, 30]);
        out.extend(tail);
        let n = (out.len() - 4) as u32;
        out[..4].copy_from_slice(&n.to_le_bytes());
        out
    }

    fn header() -> Arc<SAMFileHeader> {
        let mut h = SAMFileHeader::new();
        h.addSequence(SAMSequenceRecord::new("chr1", 10).unwrap())
            .unwrap();
        Arc::new(h)
    }

    /// Both spill decoders, and the ordinary codec
    fn read(bytes: &[u8]) -> [io::Result<SAMRecord>; 3] {
        let header = header();
        let mut codec = BAMRecordCodec::new(header.clone());
        [
            BAMRecordCodec::decode_spill(&mut &bytes[..], &header),
            BAMRecordCodec::decode_query_spill(&mut &bytes[..], &header),
            SortingCollectionCodec::decode(&mut codec, &mut &bytes[..]),
        ]
        .map(|v| v.map(|v| v.unwrap()))
    }

    /// The error of a reader that decodes all fields at once
    fn eager(bytes: &[u8]) -> BAMRecordError {
        let codec = BAMRecordCodec::new(header());
        let mut record = codec.decodeFrom(bytes).unwrap().unwrap();
        record.eagerDecode().unwrap_err()
    }

    #[test]
    fn bam_merge_keeps_opaque_tags_until_an_explicit_getter() {
        for tags in [b"HIZx".as_slice(), b"ZZZx", b"NMC"] {
            let bytes = frame(b"s\0", 2, 16, tags);
            let direct = eager(&bytes);
            for record in read(&bytes) {
                let record = record.unwrap();
                assert_eq!(record.getVariableBinaryRepresentation(), Some(&bytes[36..]));
                assert_eq!(record.getReadName(), Some("s"));
                let deferred = record.tryGetBinaryAttributes().unwrap_err();
                assert_eq!(direct.className(), deferred.className());
                assert_eq!(direct.getMessage().as_deref(), deferred.getMessageOrNull());
            }
        }
    }

    #[test]
    fn bam_merge_keeps_frame_and_cigar_error_order() {
        let good = frame(b"q\0", 1, 16, b"NMCH");
        for end in 4..good.len() {
            let [a, b, c] = read(&good[..end]).map(|record| record.unwrap_err());
            assert_eq!((a.kind(), b.kind()), (c.kind(), c.kind()));
            assert_eq!(
                (a.to_string(), b.to_string()),
                (c.to_string(), c.to_string())
            );
        }
        // HTSJDK's codec decodes no field. The first getter of the damaged one fails, before
        // anything asks for the damaged tag.
        let mut bad_name = frame(b"q\0", 1, 31, b"HIZx");
        bad_name[12] = 255;
        for (bytes, name) in [
            (bad_name, true),
            (frame(b"q\0", 1, 31, b"HIZx"), false),
            (frame(b"q\0", 1, 15, b"HIZx"), false),
        ] {
            let early = eager(&bytes);
            for record in read(&bytes) {
                let record = record.unwrap();
                let later = if name {
                    record.tryGetReadName().unwrap_err()
                } else {
                    assert_eq!(record.tryGetReadName().unwrap(), Some("q"));
                    record.getCigar().unwrap_err()
                };
                assert_eq!(early.className(), later.className());
                assert_eq!(early.getMessage().as_deref(), later.getMessageOrNull());
            }
        }
    }

    #[test]
    fn a_spill_takes_the_header_or_the_state_of_the_codec() {
        let bytes = frame(b"q\0", 1, 16, b"NMc\x03");
        let header = header();
        for record in read(&bytes) {
            let record = record.unwrap();
            let (mut one, mut two) = (Vec::new(), Vec::new());
            BAMRecordCodec::encode_mate_spill(&record, &mut one, &header).unwrap();
            BAMRecordCodec::encode_mate_spill(&record, &mut two, &mut false).unwrap();
            assert_eq!(one, two);
            assert_eq!(one[36..], bytes[36..]);
        }
    }
}
