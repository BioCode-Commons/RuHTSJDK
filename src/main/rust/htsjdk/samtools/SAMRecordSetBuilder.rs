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

//! Record collection builder with the original 48-bit seeded generator,
//! comparator-based duplicate suppression and SAM/BAM serialization.
//! Returned BuilderRecord handles share the object held by the collection.
#![allow(non_snake_case, clippy::too_many_arguments)]

use super::{
    reference::{FastaReferenceWriterBuilder, FastaReferenceWriterError},
    util::{CloseableIterator, IteratorError, SequenceUtil, SequenceUtilError, TupleElement},
    BAMFileSpan, BAMIndex, BAMReaderIndex, FactorySamReader, PlatformValue, QueryInterval,
    SAMAttributeError, SAMException, SAMFileHeader, SAMFileWriterFactory, SAMHeaderError,
    SAMProgramRecord, SAMReadGroupRecord, SAMRecord, SAMRecordComparator, SAMRecordError,
    SAMSequenceRecord, SAMTag, SAMTagValue, SAMWriterError, SamPairError, SamPairUtil,
    SamReadIterator, SamReader, SamReaderError, SamReaderFactory, SamReaderFactoryError,
    SamReaderIndexing, SamReaderType, ScoringStrategy, SortOrder, ValidationStringency,
};
use std::{
    cell::{Ref, RefCell, RefMut},
    error::Error,
    fmt, fs, io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

#[derive(Debug)]
pub struct SAMRecordSetError {
    class: &'static str,
    message: Option<String>,
    cause: Option<Box<dyn Error>>,
}
use SAMRecordSetError as Failure;
type Result<T> = std::result::Result<T, Failure>;
impl Failure {
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
    fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: Some(message.into()),
            cause: None,
        }
    }
    fn argument(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalArgumentException", message)
    }
    fn sam(message: impl Into<String>) -> Self {
        Self::new("htsjdk.samtools.SAMException", message)
    }
    fn borrowed() -> Self {
        Self::new(
            "java.lang.IllegalStateException",
            "A record is already borrowed",
        )
    }
    fn temp(error: io::Error) -> Self {
        Self {
            class: "htsjdk.samtools.util.RuntimeIOException",
            message: Some("problems creating tempfile".into()),
            cause: Some(Box::new(error)),
        }
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.class))
    }
}
impl Error for Failure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause.as_deref()
    }
}
macro_rules! convert {
    ($($ty:ty),+ $(,)?)=>{
        $(impl From<$ty> for Failure{
            fn from(e:$ty)->Self{
                Self{class:e.className(),message:Some(e.to_string()),cause:Some(Box::new(e))}
            }
        })+
    }
}
convert!(
    SAMRecordError,
    SAMAttributeError,
    SAMHeaderError,
    SequenceUtilError,
    SamPairError,
    FastaReferenceWriterError
);
impl From<SAMException> for Failure {
    fn from(e: SAMException) -> Self {
        Self {
            class: e.getClassName(),
            message: e.getMessage().map(str::to_owned),
            cause: Some(Box::new(e)),
        }
    }
}
impl From<SAMWriterError> for Failure {
    fn from(e: SAMWriterError) -> Self {
        Self {
            class: e.className(),
            message: e.getMessage(),
            cause: Some(Box::new(e)),
        }
    }
}
impl From<SamReaderFactoryError> for Failure {
    fn from(e: SamReaderFactoryError) -> Self {
        Self {
            class: e.className(),
            message: e.getMessage(),
            cause: Some(Box::new(e)),
        }
    }
}

#[derive(Clone, Debug)]
pub struct BuilderRecord(Rc<RefCell<SAMRecord>>);
impl From<SAMRecord> for BuilderRecord {
    fn from(record: SAMRecord) -> Self {
        Self(Rc::new(RefCell::new(record)))
    }
}
impl BuilderRecord {
    pub fn borrow(&self) -> Result<Ref<'_, SAMRecord>> {
        self.0.try_borrow().map_err(|_| Failure::borrowed())
    }
    pub fn borrowMut(&self) -> Result<RefMut<'_, SAMRecord>> {
        self.0.try_borrow_mut().map_err(|_| Failure::borrowed())
    }
    pub fn sameRecord(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

pub struct SAMRecordSetIterator<'a> {
    records: &'a mut Vec<BuilderRecord>,
    position: usize,
    can_remove: bool,
}
impl SAMRecordSetIterator<'_> {
    pub fn hasNext(&self) -> bool {
        self.position < self.records.len()
    }
    pub fn nextRecord(&mut self) -> std::result::Result<BuilderRecord, IteratorError> {
        self.next().ok_or(IteratorError::NoSuchElementException)
    }
    pub fn close(&mut self) {}
    pub fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        if !self.can_remove {
            return Err(IteratorError::IllegalStateException(""));
        }
        self.position -= 1;
        self.records.remove(self.position);
        self.can_remove = false;
        Ok(())
    }
}
impl Iterator for SAMRecordSetIterator<'_> {
    type Item = BuilderRecord;
    fn next(&mut self) -> Option<Self::Item> {
        let record = self.records.get(self.position)?.clone();
        self.position += 1;
        self.can_remove = true;
        Some(record)
    }
}
impl CloseableIterator for SAMRecordSetIterator<'_> {
    fn hasNext(&mut self) -> bool {
        Self::hasNext(self)
    }
    fn close(&mut self) {
        Self::close(self)
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Self::remove(self)
    }
}

// java.util.Random.next(bits), including rejection of the incomplete final
// interval in nextInt. Draw order matters even when generated reads are
// discarded by the sorted collection.
struct Random(u64);
impl Random {
    const MULTIPLIER: u64 = 0x5deece66d;
    const MASK: u64 = (1 << 48) - 1;
    fn new(seed: i64) -> Self {
        Self((seed as u64 ^ Self::MULTIPLIER) & Self::MASK)
    }
    fn next(&mut self, bits: u32) -> i32 {
        self.0 = self.0.wrapping_mul(Self::MULTIPLIER).wrapping_add(11) & Self::MASK;
        (self.0 >> (48 - bits)) as i32
    }
    fn bounded(&mut self, n: i32) -> i32 {
        if n & (n - 1) == 0 {
            return ((i64::from(n) * i64::from(self.next(31))) >> 31) as i32;
        }
        loop {
            let bits = self.next(31);
            let value = bits % n;
            if (bits - value).wrapping_add(n - 1) >= 0 {
                return value;
            }
        }
    }
}

pub struct SAMRecordSetBuilder {
    random: Random,
    header: Arc<SAMFileHeader>,
    comparator: Option<Box<dyn SAMRecordComparator + Send + Sync>>,
    records: Vec<BuilderRecord>,
    length: i32,
    use_bam: bool,
    program: Option<SAMProgramRecord>,
    group: Option<SAMReadGroupRecord>,
    nm: bool,
    unmapped_bases: bool,
}
impl Default for SAMRecordSetBuilder {
    fn default() -> Self {
        Self::new()
    }
}
impl SAMRecordSetBuilder {
    pub const DEFAULT_CHROMOSOME_LENGTH: i32 = 200_000_000;
    pub const DEFAULT_DUPLICATE_SCORING_STRATEGY: ScoringStrategy =
        ScoringStrategy::TOTAL_MAPPED_REFERENCE_LENGTH;
    pub fn new() -> Self {
        Self::withSortOrder(true, SortOrder::coordinate)
    }
    pub fn withSortOrder(sortForMe: bool, sortOrder: SortOrder) -> Self {
        Self::withReadGroup(sortForMe, sortOrder, true)
    }
    pub fn withReadGroup(sortForMe: bool, sortOrder: SortOrder, addReadGroup: bool) -> Self {
        Self::withChromosomeLength(
            sortForMe,
            sortOrder,
            addReadGroup,
            Self::DEFAULT_CHROMOSOME_LENGTH,
        )
    }
    pub fn withChromosomeLength(
        sortForMe: bool,
        sortOrder: SortOrder,
        addReadGroup: bool,
        defaultChromosomeLength: i32,
    ) -> Self {
        Self::withOptions(
            sortForMe,
            sortOrder,
            addReadGroup,
            defaultChromosomeLength,
            Self::DEFAULT_DUPLICATE_SCORING_STRATEGY,
        )
    }
    /// The Java constructor accepts a strategy but obtains its comparator
    /// directly from the sort order without applying the strategy.
    pub fn withOptions(
        sortForMe: bool,
        sortOrder: SortOrder,
        addReadGroup: bool,
        defaultChromosomeLength: i32,
        _duplicateScoringStrategy: ScoringStrategy,
    ) -> Self {
        let header = Arc::new(Self::makeDefaultHeader(
            sortOrder,
            defaultChromosomeLength,
            addReadGroup,
        ));
        let comparator = if sortForMe {
            sortOrder.getComparatorInstance()
        } else {
            None
        };
        Self {
            random: Random::new(42),
            header,
            comparator,
            records: Vec::new(),
            length: 36,
            use_bam: true,
            program: None,
            group: None,
            nm: false,
            unmapped_bases: true,
        }
    }
    pub fn makeDefaultHeader(
        sortOrder: SortOrder,
        contigLength: i32,
        addReadGroup: bool,
    ) -> SAMFileHeader {
        let mut header = SAMFileHeader::new();
        for chromosome in (1..=22)
            .map(|i| format!("chr{i}"))
            .chain(["chrX", "chrY", "chrM"].map(str::to_owned))
        {
            let sequence = SAMSequenceRecord::new(&chromosome, contigLength)
                .expect("Fixed chromosome name is valid");
            header
                .addSequence(sequence)
                .expect("Fixed chromosome names are unique");
        }
        header.setSortOrder(sortOrder);
        if addReadGroup {
            let mut group = SAMReadGroupRecord::new("1");
            group.setSample(Some("FREE_SAMPLE"));
            group.setPlatform(Some(PlatformValue::ILLUMINA.name()));
            header.setReadGroups([group]);
        }
        header
    }
    pub fn setUseBamFile(&mut self, value: bool) {
        self.use_bam = value;
    }
    pub fn setUnmappedHasBasesAndQualities(&mut self, value: bool) {
        self.unmapped_bases = value;
    }
    pub fn setReadLength(&mut self, value: i32) {
        self.length = value;
    }
    pub fn setUseNmFlag(&mut self, value: bool) {
        self.nm = value;
    }
    pub fn setRandomSeed(&mut self, value: i64) {
        self.random = Random::new(value);
    }
    pub fn size(&self) -> i32 {
        self.records.len() as i32
    }
    pub fn getRecords(&self) -> &[BuilderRecord] {
        &self.records
    }
    pub fn getHeader(&self) -> &SAMFileHeader {
        &self.header
    }
    pub fn setHeader(&mut self, header: &SAMFileHeader) -> Result<()> {
        self.header = Arc::new(header.tryClone()?);
        Ok(())
    }
    // Header edits update only members still attached to this header. setHeader
    // replaces it outright and does not retarget prior records.
    fn edit_header(&mut self, edit: impl FnOnce(&mut SAMFileHeader) -> Result<()>) -> Result<()> {
        if let Some(header) = Arc::get_mut(&mut self.header) {
            return edit(header);
        }
        let mut header = self.header.tryClone()?;
        header
            .setAttribute("VN", self.header.getVersion())
            .map_err(Failure::argument)?;
        edit(&mut header)?;
        let updated = Arc::new(header);
        for item in &self.records {
            let mut record = item.borrowMut()?;
            if record
                .getHeader()
                .is_some_and(|old| std::ptr::eq(old, self.header.as_ref()))
            {
                record.setHeaderStrict(Arc::clone(&updated))?;
            }
        }
        self.header = updated;
        Ok(())
    }
    pub fn setProgramRecord(&mut self, record: impl Into<Option<SAMProgramRecord>>) -> Result<()> {
        self.program = record.into();
        if let Some(program) = self.program.clone() {
            self.edit_header(|h| h.addProgramRecord(program).map_err(Failure::argument))?;
        }
        Ok(())
    }
    pub fn setReadGroup(&mut self, record: impl Into<Option<SAMReadGroupRecord>>) -> Result<()> {
        self.group = record.into();
        if let Some(group) = self.group.clone() {
            self.edit_header(|h| h.addReadGroup(group).map_err(Failure::argument))?;
        }
        Ok(())
    }
    fn insert(&mut self, record: BuilderRecord) -> Result<()> {
        let mut position = self.records.len();
        if let Some(cmp) = &self.comparator {
            let value = record.borrow()?;
            if self.records.is_empty() {
                cmp.compare(&value, &value)?;
            }
            let mut start = 0;
            while start < position {
                let mid = start + (position - start) / 2;
                let old = self.records[mid].borrow()?;
                match cmp.compare(&value, &old)?.cmp(&0) {
                    std::cmp::Ordering::Less => position = mid,
                    std::cmp::Ordering::Equal => return Ok(()),
                    std::cmp::Ordering::Greater => start = mid + 1,
                }
            }
        }
        self.records.insert(position, record);
        Ok(())
    }
    pub fn addRecord(&mut self, record: impl Into<BuilderRecord>) -> Result<()> {
        let record = record.into();
        {
            let value = record.borrow()?;
            if value.getReadPairedFlag()
                && !value.getMateUnmappedFlag()?
                && value.getAttribute(SAMTag::MC)?.is_none()
            {
                return Err(Failure::sam(format!(
                    "Mate Cigar tag (MC) not found in: {}",
                    value.getReadName().unwrap_or("null")
                )));
            }
        }
        self.insert(record)
    }
    pub fn iterator(&mut self) -> SAMRecordSetIterator<'_> {
        SAMRecordSetIterator {
            records: &mut self.records,
            position: 0,
            can_remove: false,
        }
    }
    fn tags(&self, read: &mut SAMRecord, group: bool) -> Result<()> {
        read.setAttribute(SAMTag::RG, SAMTagValue::from("1"))?;
        if let Some(program) = &self.program {
            read.setAttribute(
                SAMTag::PG,
                program.getProgramGroupId().map(SAMTagValue::from),
            )?;
        }
        if let Some(group) = self.group.as_ref().filter(|_| group) {
            read.setAttribute(SAMTag::RG, group.getReadGroupId().map(SAMTagValue::from))?;
        }
        Ok(())
    }
    fn fill(
        &mut self,
        read: &mut SAMRecord,
        quality: Option<&str>,
        default_quality: i32,
    ) -> Result<()> {
        let length = read
            .getCigarOrNull()?
            .map(|c| c.getReadLength())
            .filter(|n| *n != 0)
            .unwrap_or(self.length);
        if quality.is_none() {
            let n = usize::try_from(length).map_err(|_| {
                Failure::new("java.lang.NegativeArraySizeException", length.to_string())
            })?;
            let qualities = if default_quality == -1 {
                (0..n)
                    .map(|_| self.random.bounded(50) as u8)
                    .collect::<Vec<_>>()
            } else {
                vec![default_quality as u8; n]
            };
            read.setBaseQualities(qualities);
        }
        read.setReadBases(SequenceUtil::getRandomBases(
            &mut |bound| self.random.bounded(bound),
            length,
        )?);
        if let Some(quality) = quality {
            read.setBaseQualityString(quality)?;
        }
        Ok(())
    }
    fn read(
        &mut self,
        name: &str,
        contig: i32,
        start: i32,
        reverse: bool,
        unmapped: bool,
        cigar: Option<&str>,
        quality: Option<&str>,
        default_quality: i32,
    ) -> Result<SAMRecord> {
        let mut read = SAMRecord::new(Arc::clone(&self.header));
        read.setReadName(name);
        let size = self.header.getSequenceDictionary().size();
        if size <= contig {
            return Err(Failure::sam(format!("Contig too big [{size} < {contig}")));
        }
        if contig >= 0 {
            read.setReferenceIndex(contig)?;
            read.setAlignmentStart(start);
        }
        read.setReadUnmappedFlag(unmapped);
        if unmapped {
            read.setMappingQuality(SAMRecord::NO_MAPPING_QUALITY);
        } else {
            read.setReadNegativeStrandFlag(reverse);
            match cigar {
                Some(c) => read.setCigarString(c),
                None => read.setCigarString(format!("{}M", self.length).as_str()),
            }
            read.setMappingQuality(SAMRecord::UNKNOWN_MAPPING_QUALITY);
        }
        self.tags(&mut read, true)?;
        if self.nm {
            let nm = SequenceUtil::calculateSamNmTagFromCigar(&read)?;
            read.setAttribute(SAMTag::NM, SAMTagValue::Integer(nm))?;
        }
        if !unmapped || self.unmapped_bases {
            self.fill(&mut read, quality, default_quality)?;
        }
        Ok(read)
    }
    pub fn addFrag(
        &mut self,
        name: &str,
        contig: i32,
        start: i32,
        negativeStrand: bool,
    ) -> Result<BuilderRecord> {
        self.addFragWithOptions(
            name,
            contig,
            start,
            negativeStrand,
            false,
            None,
            None,
            -1,
            false,
            false,
        )
    }
    pub fn addFragWithCigar(
        &mut self,
        name: &str,
        contig: i32,
        start: i32,
        negativeStrand: bool,
        recordUnmapped: bool,
        cigar: Option<&str>,
        qualityString: Option<&str>,
        defaultQuality: i32,
    ) -> Result<BuilderRecord> {
        self.addFragWithOptions(
            name,
            contig,
            start,
            negativeStrand,
            recordUnmapped,
            cigar,
            qualityString,
            defaultQuality,
            false,
            false,
        )
    }
    pub fn addFragWithSecondary(
        &mut self,
        name: &str,
        contig: i32,
        start: i32,
        negativeStrand: bool,
        recordUnmapped: bool,
        cigar: Option<&str>,
        qualityString: Option<&str>,
        defaultQuality: i32,
        isSecondary: bool,
    ) -> Result<BuilderRecord> {
        self.addFragWithOptions(
            name,
            contig,
            start,
            negativeStrand,
            recordUnmapped,
            cigar,
            qualityString,
            defaultQuality,
            isSecondary,
            false,
        )
    }
    pub fn addFragWithOptions(
        &mut self,
        name: &str,
        contig: i32,
        start: i32,
        negativeStrand: bool,
        recordUnmapped: bool,
        cigar: Option<&str>,
        qualityString: Option<&str>,
        defaultQuality: i32,
        isSecondary: bool,
        isSupplementary: bool,
    ) -> Result<BuilderRecord> {
        let mut read = self.read(
            name,
            contig,
            start,
            negativeStrand,
            recordUnmapped,
            cigar,
            qualityString,
            defaultQuality,
        )?;
        read.setSecondaryAlignment(isSecondary);
        read.setSupplementaryAlignmentFlag(isSupplementary);
        let record = BuilderRecord::from(read);
        self.insert(record.clone())?;
        Ok(record)
    }
    pub fn addUnmappedFragment(&mut self, name: &str) -> Result<()> {
        self.addFragWithCigar(name, -1, -1, false, true, None, None, -1)
            .map(|_| ())
    }
    fn store_pair(&mut self, first: SAMRecord, second: SAMRecord) -> Result<[BuilderRecord; 2]> {
        let first = BuilderRecord::from(first);
        let second = BuilderRecord::from(second);
        self.insert(first.clone())?;
        self.insert(second.clone())?;
        Ok([first, second])
    }
    pub fn addPair(&mut self, name: &str, contig: i32, start1: i32, start2: i32) -> Result<()> {
        let first = self.random.next(1) != 0;
        let mut make = |start, reverse, first: bool| -> Result<SAMRecord> {
            let mut read = SAMRecord::new(Arc::clone(&self.header));
            read.setReadName(name);
            read.setReferenceIndex(contig)?;
            read.setAlignmentStart(start);
            read.setReadNegativeStrandFlag(reverse);
            read.setCigarString(format!("{}M", self.length).as_str());
            if self.nm {
                read.setAttribute(SAMTag::NM, SAMTagValue::Integer(0))?;
            }
            read.setMappingQuality(SAMRecord::UNKNOWN_MAPPING_QUALITY);
            read.setReadPairedFlag(true);
            read.setProperPairFlag(true);
            read.setFirstOfPairFlag(first);
            read.setSecondOfPairFlag(!first);
            self.tags(&mut read, true)?;
            self.fill(&mut read, None, -1)?;
            Ok(read)
        };
        let mut a = make(start1, false, first)?;
        let mut b = make(start2, true, !first)?;
        SamPairUtil::setMateInfoWithCigar(&mut a, &mut b, true)?;
        self.store_pair(a, b).map(|_| ())
    }
    pub fn addPairWithOptions(
        &mut self,
        name: &str,
        contig: i32,
        start1: i32,
        start2: i32,
        record1Unmapped: bool,
        record2Unmapped: bool,
        cigar1: Option<&str>,
        cigar2: Option<&str>,
        strand1: bool,
        strand2: bool,
        defaultQuality: i32,
    ) -> Result<[BuilderRecord; 2]> {
        self.addPairOnContigs(
            name,
            contig,
            contig,
            start1,
            start2,
            record1Unmapped,
            record2Unmapped,
            cigar1,
            cigar2,
            strand1,
            strand2,
            false,
            false,
            defaultQuality,
        )
    }
    pub fn addPairWithFlags(
        &mut self,
        name: &str,
        contig: i32,
        start1: i32,
        start2: i32,
        record1Unmapped: bool,
        record2Unmapped: bool,
        cigar1: Option<&str>,
        cigar2: Option<&str>,
        strand1: bool,
        strand2: bool,
        record1NonPrimary: bool,
        record2NonPrimary: bool,
        defaultQuality: i32,
    ) -> Result<[BuilderRecord; 2]> {
        self.addPairOnContigs(
            name,
            contig,
            contig,
            start1,
            start2,
            record1Unmapped,
            record2Unmapped,
            cigar1,
            cigar2,
            strand1,
            strand2,
            record1NonPrimary,
            record2NonPrimary,
            defaultQuality,
        )
    }
    pub fn addPairOnContigs(
        &mut self,
        name: &str,
        contig1: i32,
        contig2: i32,
        start1: i32,
        start2: i32,
        record1Unmapped: bool,
        record2Unmapped: bool,
        cigar1: Option<&str>,
        cigar2: Option<&str>,
        strand1: bool,
        strand2: bool,
        record1NonPrimary: bool,
        record2NonPrimary: bool,
        defaultQuality: i32,
    ) -> Result<[BuilderRecord; 2]> {
        let mut first = self.read(
            name,
            contig1,
            start1,
            strand1,
            record1Unmapped,
            cigar1,
            None,
            defaultQuality,
        )?;
        let mut second = self.read(
            name,
            contig2,
            start2,
            strand2,
            record2Unmapped,
            cigar2,
            None,
            defaultQuality,
        )?;
        first.setReadPairedFlag(true);
        first.setFirstOfPairFlag(true);
        if !record1Unmapped && !record2Unmapped {
            first.setProperPairFlag(true);
            second.setProperPairFlag(true);
        }
        second.setReadPairedFlag(true);
        second.setSecondOfPairFlag(true);
        first.setSecondaryAlignment(record1NonPrimary);
        second.setSecondaryAlignment(record2NonPrimary);
        SamPairUtil::setMateInfoWithCigar(&mut first, &mut second, true)?;
        self.store_pair(first, second)
    }
    pub fn addUnmappedPair(&mut self, name: &str) -> Result<()> {
        let first = self.random.next(1) != 0;
        let mut make = |first: bool| -> Result<SAMRecord> {
            let mut read = SAMRecord::new(Arc::clone(&self.header));
            read.setReadName(name);
            read.setReadPairedFlag(true);
            read.setReadUnmappedFlag(true);
            read.setAttribute(SAMTag::MC, None)?;
            read.setProperPairFlag(false);
            read.setFirstOfPairFlag(first);
            read.setSecondOfPairFlag(!first);
            read.setMateUnmappedFlag(true);
            // This overload always uses read group 1.
            self.tags(&mut read, false)?;
            if self.unmapped_bases {
                self.fill(&mut read, None, -1)?;
            }
            Ok(read)
        };
        let a = make(first)?;
        let b = make(!first)?;
        self.store_pair(a, b).map(|_| ())
    }
    /// Materialize the selected format as a private temporary file. The
    /// returned reader owns the directory and releases it when dropped.
    pub fn getSamReader(&mut self) -> Result<SAMRecordSetReader> {
        let directory = Temporary::new().map_err(Failure::temp)?;
        let file = directory
            .0
            .join(if self.use_bam { "temp.bam" } else { "temp.sam" });
        self.edit_header(|h| h.setAttribute("VN", Some("1.0")).map_err(Failure::argument))?;
        let mut writer =
            SAMFileWriterFactory::new().makeSAMOrBAMWriter(self.header.clone(), true, &file)?;
        let submit = self.records.iter().try_for_each(|item| -> Result<()> {
            let mut record = item.borrowMut()?;
            record.setHeaderStrict(Arc::clone(&self.header))?;
            writer.addAlignment(record.clone())?;
            Ok(())
        });
        let close = writer.close();
        submit?;
        close?;
        let reader = SamReaderFactory::makeDefault()
            .setValidationStringency(ValidationStringency::SILENT)
            .open(&file)?;
        Ok(SAMRecordSetReader {
            reader,
            _directory: directory,
        })
    }
    pub fn writeRandomReference(&self, path: impl AsRef<Path>) -> Result<()> {
        Self::writeRandomReferenceForHeader(&self.header, path)
    }
    /// Seed each contig from Objects.hash(name, length). Sequence generation
    /// is independent of the builder's fragment and quality generator.
    pub fn writeRandomReferenceForHeader(
        header: &SAMFileHeader,
        path: impl AsRef<Path>,
    ) -> Result<()> {
        let mut buffer = [0u8; 10_000];
        let mut writer = FastaReferenceWriterBuilder::new()
            .setEmitMd5(true)
            .setFastaFile(path)
            .build()?;
        let write = (|| -> Result<()> {
            for sequence in header.getSequenceDictionary().getSequences() {
                let name = sequence.getSequenceName();
                writer.startSequence(name)?;
                let length = sequence.getSequenceLength();
                let seed = 31i32
                    .wrapping_add(name.javaHashCode())
                    .wrapping_mul(31)
                    .wrapping_add(length);
                let mut random = Random::new(i64::from(seed));
                let mut written = 0;
                while written < length {
                    let n = (length - written).min(buffer.len() as i32);
                    SequenceUtil::getRandomBasesInto(
                        &mut |bound| random.bounded(bound),
                        n,
                        &mut buffer,
                    )?;
                    writer.appendBasesRange(&buffer, 0, n)?;
                    written += n;
                }
            }
            Ok(())
        })();
        let close = writer.close();
        write?;
        Ok(close?)
    }
}
impl<'a> IntoIterator for &'a mut SAMRecordSetBuilder {
    type Item = BuilderRecord;
    type IntoIter = SAMRecordSetIterator<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iterator()
    }
}
impl<'a> IntoIterator for &'a SAMRecordSetBuilder {
    type Item = &'a BuilderRecord;
    type IntoIter = std::slice::Iter<'a, BuilderRecord>;
    fn into_iter(self) -> Self::IntoIter {
        self.records.iter()
    }
}

struct Temporary(PathBuf);
impl Temporary {
    fn new() -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        loop {
            let path = std::env::temp_dir().join(format!(
                "sam-record-set.{}.{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }
}
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// File-backed reader returned by SAMRecordSetBuilder.getSamReader.
pub struct SAMRecordSetReader {
    reader: FactorySamReader<'static>,
    _directory: Temporary,
}
type ReadResult<T> = std::result::Result<T, SamReaderError>;
impl SamReaderIndexing<'static> for SAMRecordSetReader {
    fn getIndex(&mut self) -> ReadResult<&mut (dyn BAMIndex + 'static)> {
        self.reader.getIndex()
    }
    fn hasBrowseableIndex(&mut self) -> ReadResult<bool> {
        self.reader.hasBrowseableIndex()
    }
    fn getBrowseableIndex(&mut self) -> ReadResult<&mut (dyn BAMReaderIndex<'static> + 'static)> {
        self.reader.getBrowseableIndex()
    }
    fn iteratorForSpan(&mut self, span: &BAMFileSpan) -> ReadResult<SamReadIterator<'_>> {
        self.reader.iteratorForSpan(span)
    }
    fn getFilePointerSpanningReads(&self) -> ReadResult<BAMFileSpan> {
        self.reader.getFilePointerSpanningReads()
    }
}
impl SamReader<'static> for SAMRecordSetReader {
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        self.reader.getFileHeader()
    }
    fn r#type(&mut self) -> ReadResult<SamReaderType> {
        self.reader.r#type()
    }
    fn getResourceDescription(&self) -> &str {
        self.reader.getResourceDescription()
    }
    fn hasIndex(&self) -> bool {
        self.reader.hasIndex()
    }
    fn indexing(&mut self) -> &mut dyn SamReaderIndexing<'static> {
        self
    }
    fn iterator(&mut self) -> ReadResult<SamReadIterator<'_>> {
        self.reader.iterator()
    }
    fn close(&mut self) -> ReadResult<()> {
        self.reader.close()
    }
    fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> ReadResult<SamReadIterator<'_>> {
        self.reader.query(intervals, contained)
    }
    fn queryUnmapped(&mut self) -> ReadResult<SamReadIterator<'_>> {
        self.reader.queryUnmapped()
    }
    fn queryAlignmentStart(
        &mut self,
        sequence: &str,
        start: i32,
    ) -> ReadResult<SamReadIterator<'_>> {
        self.reader.queryAlignmentStart(sequence, start)
    }
}
