/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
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

//! Record-local checks on complete BAM frames. Any field outside the
//! supported subset sends the original frame through SamFileValidator. In
//! particular the workers never call a lenient getter, emit a warning, touch
//! a reference source or construct a list of errors for a damaged record.
use super::*;
use crate::htsjdk::samtools::{
    binary_tag_codec::ScalarTags,
    reference::ReferenceSequence,
    util::parallelism::{threads, Ordered},
    BAMRecord, BAMRecordCodec, SamReadIterator,
};
use std::{collections::VecDeque, sync::Arc};

// Equivalence: EQH-VALIDATION-BATCHES
pub(super) enum Row<'a> {
    Full(Box<SAMRecord>),
    Checked(&'a str, &'a Checked, Option<&'a str>),
}

pub(super) enum Nm {
    Valid,
    Missing,
    Mismatch(i32, i32),
}

pub(super) struct Checked {
    pub index: i32,
    pub start: i32,
    pub flags: u16,
    pub mate: i32,
    pub mate_start: i32,
    pub length: i32,
    pub mate_length: Option<i32>,
    pub qualities: [u8; 2],
    pub nm: Nm,
}

impl Checked {
    // Equivalence: EQH-VALIDATION-BATCHES
    // Restrict this proof to a single positive M, mapped read and (if
    // paired) mapped mate. The more general checks stay in their original
    // order, including all lazy decoding and tag coercions.
    fn check(
        f: &[u8; 32],
        v: &[u8],
        header: &SAMFileHeader,
        reference: Option<&ReferenceSequence>,
        bisulfite: bool,
    ) -> Option<Self> {
        let int = |i: usize| i32::from_le_bytes(f[i..i + 4].try_into().unwrap());
        let flags = u16::from_le_bytes([f[14], f[15]]);
        let paired = flags & 1 != 0;
        let index = int(0);
        let start = int(4).checked_add(1)?;
        let length = int(16);
        let mate = int(20);
        let mate_start = int(24).checked_add(1)?;
        if flags & 0x90c != 0
            || int(28) == i32::MIN
            || length <= 0
            || start <= 0
            || f[12..14] != [1, 0]
        {
            return None;
        }
        let sequence = header.getSequenceByIndex(index)?;
        if sequence.getSequenceName()? == "*"
            || start.checked_add(length - 1)? > sequence.getSequenceLength()
        {
            return None;
        }
        if paired {
            let other = header.getSequenceByIndex(mate)?;
            if other.getSequenceName()? == "*"
                || mate_start <= 0
                || mate_start > other.getSequenceLength()
                || flags & 0xc0 == 0
            {
                return None;
            }
        } else if flags & 0xe2 != 0 || mate != -1 || mate_start != 0 {
            return None;
        }

        let (name, rest) = v.split_at_checked(usize::from(f[8]))?;
        if !name.strip_suffix(&[0])?.is_ascii() {
            return None;
        }
        let (word, rest) = rest.split_first_chunk::<4>()?;
        let word = u32::from_le_bytes(*word);
        if word & 15 != 0 || word >> 4 != length as u32 {
            return None;
        }
        let n = length as usize;
        let (packed, rest) = rest.split_at_checked(n.div_ceil(2))?;
        let (qual, tags) = rest.split_at_checked(n)?;
        let mut low = u8::MAX;
        let mut high = 0;
        for &q in qual {
            low = low.min(q);
            high = high.max(q);
        }
        if high > 93 || qual == [9] {
            return None;
        }

        let fields = ScalarTags::skim(tags)?;
        let stored = fields.validation_nm(tags)?;
        let group = fields.string(tags, SAMTag::RG.getBinaryTag())??;
        if header.getReadGroup(group)?.getId()? != group {
            return None;
        }
        let mut mate_length = None;
        if paired {
            if let Some(mc) = fields.string(tags, SAMTag::MC.getBinaryTag())? {
                let digits = mc.strip_suffix('M')?;
                if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let len = digits.parse::<i32>().ok()?;
                if mate_start.checked_add(len - 1)?
                    > header.getSequenceByIndex(mate)?.getSequenceLength()
                {
                    return None;
                }
                mate_length = Some(len);
            }
        }
        let base = |i: usize| {
            let byte = packed[i / 2];
            BAMRecord::BASES[usize::from(if i.is_multiple_of(2) {
                byte >> 4
            } else {
                byte & 15
            })]
        };
        if let Some(e2) = fields.string(tags, SAMTag::E2.getBinaryTag())? {
            if e2.len() != n
                || e2.bytes().enumerate().any(|(i, b)| {
                    let a = base(i);
                    !SequenceUtil::isNoCall(a)
                        && !SequenceUtil::isNoCall(b)
                        && SequenceUtil::basesEqual(a, b)
                })
            {
                return None;
            }
        }
        if fields
            .string(tags, SAMTag::U2.getBinaryTag())?
            .is_some_and(|u| u.len() != n)
        {
            return None;
        }
        let nm = match (stored, reference) {
            (None, _) => Nm::Missing,
            (Some(_), None) => Nm::Valid,
            (Some(stored), Some(sequence)) => {
                let target = sequence.getBases().get(start as usize - 1..)?.get(..n)?;
                let mut actual = 0;
                for (i, &b) in target.iter().enumerate() {
                    let equal = if bisulfite {
                        SequenceUtil::bisulfiteBasesEqualOnStrand(flags & 16 != 0, base(i), b)
                    } else {
                        SequenceUtil::basesEqual(base(i), b)
                    };
                    actual += i32::from(!equal);
                }
                if actual == stored {
                    Nm::Valid
                } else {
                    Nm::Mismatch(stored, actual)
                }
            }
        };
        Some(Self {
            index,
            start,
            flags,
            mate,
            mate_start,
            length,
            mate_length,
            qualities: [low, high],
            nm,
        })
    }
}

struct Batch {
    bytes: Vec<u8>,
    rows: Vec<Option<Checked>>,
    offset: usize,
    next: usize,
}

impl Batch {
    // Equivalence: EQH-VALIDATION-BATCHES
    fn check(
        bytes: Vec<u8>,
        header: &SAMFileHeader,
        reference: Option<&ReferenceSequence>,
        bisulfite: bool,
    ) -> Self {
        let mut rest = &bytes[..];
        let mut rows = Vec::with_capacity((bytes.len() / 256).min(256));
        while let Some((f, v, tail)) = BAMRecordCodec::checked_frame(rest) {
            rows.push(Checked::check(f, v, header, reference, bisulfite));
            rest = tail;
        }
        debug_assert!(rest.is_empty());
        Self {
            bytes,
            rows,
            offset: 0,
            next: 0,
        }
    }
    fn row<'a>(&'a mut self, codec: &BAMRecordCodec<'_>, header: &'a SAMFileHeader) -> Row<'a> {
        let (f, v, tail) =
            BAMRecordCodec::checked_frame(&self.bytes[self.offset..]).expect("complete frame");
        self.offset = self.bytes.len() - tail.len();
        let row = &self.rows[self.next];
        self.next += 1;
        match row {
            Some(r) => Row::Checked(
                std::str::from_utf8(&v[..usize::from(f[8]) - 1]).expect("ASCII"),
                r,
                header
                    .getSequenceByIndex(r.index)
                    .and_then(|s| s.getSequenceName()),
            ),
            None => {
                let mut bam = codec
                    .decode_fields(f, v)
                    .expect("checked reference indices");
                bam.setValidationStringency(ValidationStringency::SILENT);
                Row::Full(bam.into_boxed_reader_record())
            }
        }
    }
}

// The iterator's original lookahead (often a split frame) stays on the
// reader. Each such record precedes the corresponding flat batch.
struct Pending {
    first: std::result::Result<Box<SAMRecord>, SamReaderError>,
    has_batch: bool,
}

pub(super) struct Batches {
    header: Arc<SAMFileHeader>,
    codec: BAMRecordCodec<'static>,
    pending: VecDeque<Pending>,
    jobs: Ordered<Batch>,
    active: Option<Batch>,
    end: bool,
    bisulfite: bool,
}

impl Batches {
    pub fn new(header: Arc<SAMFileHeader>, bisulfite: bool) -> Self {
        Self {
            codec: BAMRecordCodec::new(header.clone()),
            header,
            pending: VecDeque::new(),
            jobs: Ordered::new(),
            active: None,
            end: false,
            bisulfite,
        }
    }
    // Equivalence: EQH-VALIDATION-BATCHES
    // Only lend out a sequence the walker has already returned. Drain at
    // changes of contig, then let the ordinary record decide whether to
    // fetch the next sequence at all.
    pub fn next(
        &mut self,
        iter: &mut SamReadIterator<'_>,
        walker: Option<&ReferenceSequenceFileWalker<'_>>,
    ) -> Option<Result<Row<'_>>> {
        if self
            .active
            .as_ref()
            .is_some_and(|batch| batch.next < batch.rows.len())
        {
            return Some(Ok(self
                .active
                .as_mut()
                .unwrap()
                .row(&self.codec, &self.header)));
        }
        self.active = None;
        let reference = walker.and_then(|w| w.cached());
        let parallel = threads() > 1;
        // At most 32 lookaheads and 16 batches by default, at most
        // one BGZF block of payload per entry. A long read drains the queue.
        while !self.end && self.pending.len() < (4 * threads()).min(32) && !self.jobs.is_full() {
            let frames = if walker.is_some() && reference.is_none() {
                None
            } else {
                iter.validation_frames(reference.map(|r| r.getContigIndex()))
            };
            if frames.is_none() && !self.pending.is_empty() {
                break;
            }
            let first = iter.next()?;
            self.end = first.is_err() || !iter.hasNext();
            self.pending.push_back(Pending {
                first: first.map(Box::new),
                has_batch: frames.as_ref().is_some_and(|bytes| !bytes.is_empty()),
            });
            let Some(bytes) = frames else { break };
            if bytes.is_empty() {
                if !parallel {
                    break;
                }
                continue;
            }
            let header = self.header.clone();
            let sequence = reference.cloned();
            let bisulfite = self.bisulfite;
            let check = move || Batch::check(bytes, &header, sequence.as_deref(), bisulfite);
            if !parallel {
                self.active = Some(check());
                break;
            }
            self.jobs.submit(check);
        }
        let Pending { first, has_batch } = self.pending.pop_front()?;
        if self.end && self.pending.is_empty() {
            iter.warn_validation_end();
        }
        if parallel && has_batch {
            self.active = self.jobs.take();
        }
        Some(first.map(Row::Full).map_err(Into::into))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{
        reference::ReferenceSequenceFileFactory, util::BlockCompressedOutputStream,
        SamReaderFactory, SamReaderFactoryOption,
    };
    use std::{cell::Cell, fs, path::Path};

    /// The progress hook sees only the records that take the ordinary way.
    struct Hooks<'a>(bool, &'a Cell<usize>);
    impl SamValidationHooks for Hooks<'_> {
        type Order = ();
        fn pairOrder(&mut self) {}
        fn allow_batches(&self) -> bool {
            self.0
        }
        fn progress(&mut self, _: &SAMRecord) -> io::Result<()> {
            self.1.set(self.1.get() + 1);
            Ok(())
        }
    }

    const DAMAGE: u8 = 9;

    /// Pairs of reads of 20 times A on two contigs. One kind of damage for the record `at`.
    fn file(count: usize, at: usize, damage: u8) -> Vec<u8> {
        let text = "@HD\tVN:1.6\tSO:coordinate\n@SQ\tSN:c1\tLN:9000\n@SQ\tSN:c2\tLN:9000\n\
                    @RG\tID:g\tSM:s\tPL:ILLUMINA\n";
        let mut bam = b"BAM\x01".to_vec();
        bam.extend((text.len() as i32).to_le_bytes());
        bam.extend(text.as_bytes());
        bam.extend(2i32.to_le_bytes());
        for name in [b"c1\0", b"c2\0"] {
            bam.extend(3i32.to_le_bytes());
            bam.extend(name);
            bam.extend(9000i32.to_le_bytes());
        }
        for i in 0..count {
            let kind = if i == at { damage } else { 0 };
            let (first, half) = (i % 2 == 0, count / 2);
            let place = |i: usize| (i32::from(i >= half), (i % half * 10) as i32);
            let ((mut contig, start), (mate, mate_start)) = (place(i), place(i ^ 1));
            let mut flags: u16 = if first { 65 } else { 129 };
            let (mut cigar, mut nm, mut group) = (20u32 << 4, &b"NMC\0"[..], &b"RGZg\0"[..]);
            match kind {
                1 => flags |= 16,
                2 => flags &= !1,
                3 => cigar = 19 << 4,
                4 => nm = b"NMC\x05",
                5 => nm = b"",
                6 => group = b"RGZh\0",
                7 => group = b"RGZg",
                8 => nm = b"NMBc\xff\xff\xff\xff",
                DAMAGE => contig = 7,
                _ => {}
            }
            let name = format!("r{:04}\0", i / 2);
            let mut body = Vec::new();
            for value in [contig, start] {
                body.extend(value.to_le_bytes());
            }
            body.extend([name.len() as u8, 30, 0, 0, 1, 0]);
            body.extend(flags.to_le_bytes());
            for value in [20, mate, mate_start, 0] {
                body.extend(i32::to_le_bytes(value));
            }
            body.extend(name.as_bytes());
            body.extend(cigar.to_le_bytes());
            body.extend([0x11; 10]);
            body.extend([30; 20]);
            body.extend(nm);
            body.extend(group);
            bam.extend((body.len() as i32).to_le_bytes());
            bam.extend(body);
        }
        let mut file = Vec::new();
        let mut stream = BlockCompressedOutputStream::new(&mut file, None).unwrap();
        stream.write_all(&bam).unwrap();
        stream.close().unwrap();
        drop(stream);
        file
    }

    /// The report, the result, and how many records took the ordinary way.
    fn validate(directory: &Path, reference: bool, limit: i32, ahead: bool) -> (String, usize) {
        let (mut report, ordinary) = (Vec::new(), Cell::new(0));
        let mut fasta = reference.then(|| {
            ReferenceSequenceFileFactory::getReferenceSequenceFile(directory.join("r.fa")).unwrap()
        });
        let mut factory = SamReaderFactory::makeDefault();
        let mut reader = factory
            .setValidationStringency(ValidationStringency::SILENT)
            .enable([SamReaderFactoryOption::VALIDATE_CRC_CHECKSUMS])
            .openPath(directory.join("in.bam"))
            .unwrap();
        let hooks = Hooks(ahead, &ordinary);
        let mut validator = SamFileValidator::newWithHooks(&mut report, 100, hooks);
        validator.setVerbose(true, limit);
        let fasta = fasta
            .as_mut()
            .map(|file| file.as_mut() as &mut dyn ReferenceSequenceFile);
        let result = validator.validateSamFileVerbose(&mut reader, fasta);
        let result = format!("{:?}", result.map_err(|error| error.to_string()));
        drop(validator);
        (String::from_utf8(report).unwrap() + &result, ordinary.get())
    }

    #[test]
    fn a_batch_finds_what_single_records_find() {
        let directory = std::env::temp_dir().join(format!("validation-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let contig = "A".repeat(9000);
        fs::write(
            directory.join("r.fa"),
            format!(">c1\n{contig}\n>c2\n{contig}\n"),
        )
        .unwrap();
        fs::write(
            directory.join("r.fa.fai"),
            "c1\t9000\t4\t9000\t9001\nc2\t9000\t9009\t9000\t9001\n",
        )
        .unwrap();
        let count = 1400;
        let mut reports = HashSet::new();
        for damage in 0..=DAMAGE {
            // The first records, both ends of the first run and of the contigs, and the last ones.
            for at in [0, 1, 2, 255, 256, 257, 258, 699, 700, 1398, 1399] {
                fs::write(directory.join("in.bam"), file(count, at, damage)).unwrap();
                for (reference, limit) in [(false, 100), (true, 100), (true, 1)] {
                    let (one, all) = validate(&directory, reference, limit, false);
                    let (batch, few) = validate(&directory, reference, limit, true);
                    assert_eq!(one, batch, "damage {damage} of record {at}");
                    if damage == 0 {
                        assert!(one.starts_with("No errors found"), "{one}");
                        // Without native inflation every record takes the ordinary way.
                        let most = [count, count / 20][usize::from(cfg!(feature = "libdeflate"))];
                        assert!(all == count && few <= most, "{few} ordinary records");
                    }
                    reports.insert(one);
                }
            }
        }
        // No kind of damage goes unnoticed.
        assert!(reports.len() > 9 * 11, "{}", reports.len());
        fs::remove_dir_all(&directory).unwrap();
    }
}
