//! Loci of aligned bases: EQH-LOCUS-PAGES and EQH-LOCUS-COUNTER.
use crate::htsjdk::samtools::util::{
    AbstractLocusInfo, CountingLocusIterator, EdgeReadIterator, EdgingRecordAndOffset,
    IntervalList, Locus, LocusCounter, LocusInfo, LocusIteratorError, RecordAndOffset,
    SamLocusIterator,
};
use crate::htsjdk::samtools::{
    SAMRecord, SamInputResource, SamReader, SamReaderFactory, ValidationStringency,
};
use crate::testing::{rounds, Random};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;

const CONTIGS: [i32; 4] = [300, 64, 130, 3_000_000];

/// The options of an iterator. What is not set has the usual value.
#[derive(Clone, Copy, Debug)]
struct Options {
    quality: Option<i32>,
    mapping_quality: Option<i32>,
    most_reads: Option<i32>,
    all_vendor_qualities: bool,
    uncovered: bool,
    indels: bool,
    filters: bool,
}

#[derive(Debug)]
struct Case {
    /// Whether there is a long sequence
    long: bool,
    sam: String,
    intervals: Option<String>,
    options: Options,
}

fn header(order: &str, contigs: usize) -> String {
    let mut text = format!("@HD\tVN:1.6\tSO:{order}\n");
    for (i, length) in CONTIGS[..contigs].iter().enumerate() {
        writeln!(text, "@SQ\tSN:c{i}\tLN:{length}").unwrap();
    }
    text
}

/// A position that often lies next to the end of a page of 64 loci
fn place(random: &mut Random, length: i32) -> i32 {
    let length = length.min(320) as usize;
    let place = match random.below(3) {
        0 => 1 + random.below(length),
        1 => 64 * random.below(length / 64 + 1) + random.below(4),
        _ => 40 + random.below(12),
    };
    place.clamp(1, length) as i32
}

/// The operators of a read, and the number of its bases
fn cigar(random: &mut Random, long: bool) -> (String, usize) {
    if random.one_in(25) {
        return ("*".to_owned(), 10);
    }
    let (mut text, mut bases) = (String::new(), 0);
    if random.one_in(4) {
        let n = 1 + random.below(5);
        let start = random.pick(&["S", "I", "H", "P"]);
        write!(text, "{n}{start}").unwrap();
        bases += if "SI".contains(start) { n } else { 0 };
    }
    for i in 0..1 + random.below(4) {
        if i > 0 {
            let kind = random.pick(&["I", "D", "N", "D", "I", "P"]);
            let n = match random.below(4) {
                0 if kind == "N" && long => 50_000 + random.below(50_000),
                0 if kind != "I" => 60 + random.below(80),
                _ => 1 + random.below(6),
            };
            write!(text, "{n}{kind}").unwrap();
            bases += if kind == "I" { n } else { 0 };
        }
        let n = random.pick(&[1, 5, 17, 30, 64, 70]);
        write!(text, "{n}{}", random.pick(&["M", "M", "M", "=", "X"])).unwrap();
        bases += n;
    }
    if random.one_in(5) {
        let end = random.pick(&["3S", "2I", "4D", "3N", "1H"]);
        text += end;
        bases += match end {
            "3S" => 3,
            "2I" => 2,
            _ => 0,
        };
    }
    (text, bases)
}

fn read(random: &mut Random, i: usize, contig: usize, start: i32, long: bool) -> String {
    let mut flag = random.pick(&[0, 0, 0, 16, 0, 0]);
    for bit in [4, 256, 512, 1024, 2048] {
        flag |= if random.one_in(15) { bit } else { 0 };
    }
    let quality = random.pick(&[0, 9, 10, 30, 60, 255]);
    let (cigar, bases) = cigar(random, long);
    // Some reads have too few or too many bases.
    let bases = match random.below(40) {
        0 => bases + 2,
        1 => bases.saturating_sub(3).max(1),
        _ => bases,
    };
    let mut text = format!("r{i}\t{flag}\tc{contig}\t{start}\t{quality}\t{cigar}\t*\t0\t0\t");
    let has_bases = !random.one_in(12);
    match has_bases {
        true => text.extend((0..bases).map(|i| b"ACGT"[i % 4] as char)),
        false => text.push('*'),
    }
    text.push('\t');
    match has_bases && !random.one_in(8) {
        true => text.extend((0..bases).map(|_| random.pick(b"!!#5555I~") as char)),
        false => text.push('*'),
    }
    text + "\n"
}

fn case(random: &mut Random) -> Case {
    let long = random.one_in(6);
    let contigs = if long { 4 } else { 3 };
    let mut places = random.many(25, |random| {
        let contig = random.below(contigs);
        (contig, place(random, CONTIGS[contig]))
    });
    places.sort_unstable();
    // Some files are not sorted.
    if random.one_in(5) && !places.is_empty() {
        for _ in 0..1 + random.below(3) {
            let (a, b) = (random.below(places.len()), random.below(places.len()));
            places.swap(a, b);
        }
    }
    let order = random.pick(&["coordinate", "coordinate", "coordinate", "unsorted"]);
    let mut sam = header(order, contigs);
    for (i, (contig, start)) in places.into_iter().enumerate() {
        sam += &read(random, i, contig, start, long);
    }
    for i in 0..random.below(3) {
        writeln!(sam, "u{i}\t4\t*\t0\t0\t*\t*\t0\t0\tACG\t!!!").unwrap();
    }
    let intervals = random.one_in(3).then(|| {
        let mut text = header("coordinate", contigs);
        for i in 0..random.below(7) {
            let contig = random.below(contigs);
            let start = place(random, CONTIGS[contig]);
            let end = (start + random.below(90) as i32).min(CONTIGS[contig]);
            writeln!(text, "c{contig}\t{start}\t{end}\t+\ti{i}").unwrap();
        }
        text
    });
    let options = Options {
        quality: random.pick(&[None, None, Some(0), Some(1), Some(20), Some(-3)]),
        mapping_quality: random.pick(&[None, None, Some(0), Some(10)]),
        most_reads: random.pick(&[None, None, None, Some(1), Some(2), Some(4)]),
        all_vendor_qualities: random.one_in(2),
        // The long sequence would give millions of loci.
        uncovered: !(long && intervals.is_none()) && random.one_in(2),
        indels: random.one_in(2),
        filters: !random.one_in(5),
    };
    Case {
        long,
        sam,
        intervals,
        options,
    }
}

/// What a caller sees of a locus
trait Shown {
    fn show(&self, text: &mut String);
}
fn show_reads(kind: &str, reads: &[RecordAndOffset], text: &mut String) {
    for read in reads {
        let name = read.getReadName().unwrap().unwrap();
        write!(text, " {kind}{name}+{}", read.getOffset()).unwrap();
    }
}
impl Shown for LocusInfo {
    fn show(&self, text: &mut String) {
        write!(text, " {}", self.size()).unwrap();
        show_reads("", self.getRecordAndOffsets(), text);
        show_reads("D", self.getDeletedInRecord(), text);
        show_reads("I", self.getInsertedInRecord(), text);
    }
}
impl Shown for AbstractLocusInfo<EdgingRecordAndOffset> {
    fn show(&self, text: &mut String) {
        write!(text, " {}", self.size()).unwrap();
        for read in self.getRecordAndOffsets() {
            let (kind, name) = (
                format!("{:?}", read.getType()),
                read.getReadName().unwrap().unwrap(),
            );
            let (offset, length) = (read.getOffset(), read.getLength());
            let position = read.getRefPos();
            write!(text, " {}{name}+{offset}/{length}@{position}", &kind[..1]).unwrap();
        }
    }
}

type Counts = Vec<(String, i32, i32)>;

/// Keeps the reads, their offsets and the positions that it is told, and does this a second time
/// in a table of its own, which it cleans only by the first position.
#[derive(Default)]
struct Reads {
    own: BTreeMap<i32, Counts>,
}
impl LocusCounter for Reads {
    type Counts = Counts;
    fn clear(counts: &mut Counts) {
        counts.clear();
    }
    fn count<'r>(
        &'r mut self,
        record: &'r Arc<SAMRecord>,
        first: Option<i32>,
    ) -> impl FnMut(i32, i32, &mut Counts) {
        match first {
            None => self.own.clear(),
            // Positions wrap around behind the largest one.
            Some(first) => self.own.retain(|at, _| at.wrapping_sub(first) >= 0),
        }
        move |offset, position, counts| {
            let own = self.own.entry(position).or_default();
            assert_eq!(counts, own, "position {position}, first {first:?}");
            let name = record.getReadName().unwrap().to_owned();
            counts.push((name, offset, position));
            own.clone_from(counts);
        }
    }
}

type Table = Rc<RefCell<BTreeMap<i32, Vec<(String, i32, i32)>>>>;

/// Counts some reads by itself, from their blocks, and leaves the others to the iterator
struct Late {
    own: Table,
    pending: Vec<Arc<SAMRecord>>,
    direct: bool,
    random: Random,
    /// How often a read was kept, and how often some were handed back
    calls: Rc<RefCell<[usize; 2]>>,
}
impl LocusCounter for Late {
    type Counts = Counts;
    fn clear(counts: &mut Counts) {
        counts.clear();
    }
    fn defer(&mut self, record: &Arc<SAMRecord>, first: Option<i32>) -> bool {
        if first.is_none() {
            self.own.borrow_mut().clear();
            self.pending.clear();
            self.direct = false;
        }
        self.direct |= self.random.one_in(5);
        if self.direct {
            return false;
        }
        for block in record.getAlignmentBlocks().unwrap() {
            for i in 0..block.getLength() {
                let position = block.getReferenceStart().wrapping_add(i);
                let name = record.getReadName().unwrap().to_owned();
                let offset = block.getReadStart() - 1 + i;
                let mut own = self.own.borrow_mut();
                own.entry(position)
                    .or_default()
                    .push((name, offset, position));
            }
        }
        self.pending.push(Arc::clone(record));
        self.calls.borrow_mut()[0] += 1;
        true
    }
    fn resume(&mut self) -> Vec<Arc<SAMRecord>> {
        self.calls.borrow_mut()[1] += usize::from(!self.pending.is_empty());
        std::mem::take(&mut self.pending)
    }
    fn count<'r>(
        &'r mut self,
        record: &'r Arc<SAMRecord>,
        _: Option<i32>,
    ) -> impl FnMut(i32, i32, &mut Counts) {
        move |offset, position, counts| {
            let name = record.getReadName().unwrap().to_owned();
            counts.push((name, offset, position));
        }
    }
}

fn open(sam: &str) -> Box<dyn SamReader<'static>> {
    let mut factory = SamReaderFactory::make();
    factory.setValidationStringency(ValidationStringency::SILENT);
    let input = SamInputResource::ofInputStream(Cursor::new(sam.as_bytes().to_vec()));
    Box::new(factory.openResource(input).unwrap())
}

fn failure(error: &LocusIteratorError) -> String {
    let message = error.getMessage().unwrap_or("null".to_owned());
    format!("! {}: {message}\n", error.className())
}

/// Run the iterator and write down its loci. With `random` the loci are lent or given away in a
/// random order, with calls of `hasNext` between them.
macro_rules! traverse {
    ($iterator:expr, $options:expr, $random:expr, $show:expr) => {{
        let run = || -> Result<String, LocusIteratorError> {
            let mut text = String::new();
            let options: &Options = $options;
            let mut iterator = $iterator?;
            if let Some(quality) = options.quality {
                iterator.setQualityScoreCutoff(quality)?;
            }
            if let Some(quality) = options.mapping_quality {
                iterator.setMappingQualityScoreCutoff(quality);
            }
            if let Some(most) = options.most_reads {
                iterator.setMaxReadsToAccumulatePerLocus(most)?;
            }
            iterator.setIncludeNonPfReads(options.all_vendor_qualities);
            iterator.setEmitUncoveredLoci(options.uncovered)?;
            iterator.setIncludeIndels(options.indels)?;
            if !options.filters {
                iterator.setSamFilters(None);
            }
            let random: Option<&mut Random> = $random;
            let show = $show;
            let mut step = |text: &mut String, random: Option<&mut Random>| {
                let (looks, lent) = random.map_or((0, false), |random| {
                    (random.below(4).saturating_sub(1), random.one_in(2))
                });
                let mut more = None;
                for _ in 0..looks {
                    let next = iterator.hasNext()?;
                    assert!(more.is_none_or(|more| more == next));
                    more = Some(next);
                }
                let found = match lent {
                    true => iterator.lendLocus()?.map(|locus| show(locus, text)),
                    false => iterator.nextLocus()?.map(|locus| show(&locus, text)),
                };
                assert!(more.is_none_or(|more| more == found.is_some()));
                Ok::<_, LocusIteratorError>(found.is_some())
            };
            let mut random = random;
            loop {
                match step(&mut text, random.as_deref_mut()) {
                    Ok(true) => (),
                    Ok(false) => return Ok(text),
                    Err(error) => return Ok(text + &failure(&error)),
                }
            }
        };
        run().unwrap_or_else(|error| failure(&error))
    }};
}

fn show<K: Locus + Shown>(locus: &K, text: &mut String) {
    write!(text, "{}:{}", locus.getSequenceIndex(), locus.getPosition()).unwrap();
    locus.show(text);
    text.push('\n');
}

/// FNV-1a
fn hash(start: u64, text: &str) -> u64 {
    text.bytes().fold(start, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn loci_are_those_of_htsjdk() {
    const GROUPS: usize = RECORDED.len();
    let mut found = [[0xcbf2_9ce4_8422_2325; 2]; GROUPS];
    let mut random = Random::new(1);
    let mut calls = Random::new(2);
    let (mut failed, mut counted, mut limited) = ([0; 2], 0, 0);
    for round in 0..rounds(15 * GROUPS) {
        let case = case(&mut random);
        let (sam, options) = (&case.sam, &case.options);
        let list = case.intervals.as_ref();
        let list = list.map(|text| IntervalList::fromReader(text.as_bytes()).unwrap());
        let list = list.as_ref();

        let run = |calls: Option<&mut Random>| {
            let mut reader = open(sam);
            let iterator = SamLocusIterator::withOptions(&mut *reader, list, false);
            traverse!(iterator, options, calls, show::<LocusInfo>)
        };
        let expected = run(None);
        assert_eq!(run(Some(&mut calls)), expected, "round {round}: {case:?}");

        // The other iterator refuses all options but one.
        let edge_options = Options {
            quality: None,
            most_reads: None,
            uncovered: true,
            indels: false,
            ..*options
        };
        let long = case.long && list.is_none();
        let run = |calls: Option<&mut Random>| {
            if long {
                return String::new();
            }
            let mut reader = open(sam);
            let iterator = EdgeReadIterator::withOptions(&mut *reader, list, false);
            traverse!(iterator, &edge_options, calls, show::<AbstractLocusInfo<_>>)
        };
        let edges = run(None);
        assert_eq!(run(Some(&mut calls)), edges, "round {round}: {case:?}");

        // The counter cannot take indels.
        let options = &Options {
            indels: false,
            ..*options
        };
        let expected_counts = match case.options.indels {
            false => expected.clone(),
            true => {
                let mut reader = open(sam);
                let iterator = SamLocusIterator::withOptions(&mut *reader, list, false);
                traverse!(iterator, options, None, show::<LocusInfo>)
            }
        };
        for calls in [None, Some(&mut calls)] {
            let mut reader = open(sam);
            let counter = Reads::default();
            let iterator = CountingLocusIterator::withCounter(&mut *reader, list, false, counter);
            let counts = traverse!(
                iterator,
                options,
                calls,
                |locus: &CountedReads, text: &mut String| {
                    let place = (locus.getSequenceIndex(), locus.getPosition());
                    write!(text, "{}:{} {}", place.0, place.1, locus.size()).unwrap();
                    for (name, offset, position) in locus.counts() {
                        write!(text, " {name}+{offset}").unwrap();
                        assert_eq!(*position, place.1);
                    }
                    text.push('\n');
                }
            );
            assert_eq!(counts, expected_counts, "round {round}: {case:?}");
        }
        for (i, text) in [&expected, &edges].into_iter().enumerate() {
            found[round % GROUPS][i] = hash(found[round % GROUPS][i], text);
            failed[i] += usize::from(text.contains('!'));
        }
        counted += expected_counts
            .lines()
            .filter(|line| line.contains('+'))
            .count();
        limited += usize::from(options.most_reads.is_some());
    }
    assert!(failed[0] > 10 && failed[1] > 10 && counted > 5_000 && limited > 30);
    if rounds(1) == 1 {
        assert_eq!(found, RECORDED);
    }
}
type CountedReads = crate::htsjdk::samtools::util::CountedLocus<Reads>;

/// The same loci, written down by a program that uses HTSJDK 5.0.0
const RECORDED: [[u64; 2]; 8] = [
    [0x2db4_0ef5_375c_fe5b, 0xbe07_9503_cb94_a4a9],
    [0x3d0d_d235_44c4_de69, 0x25ad_9ad7_b10a_87c2],
    [0xef7b_c026_c7a5_ac0c, 0x2abd_f3ba_8331_019f],
    [0x2a5d_e38e_877b_891f, 0x6600_fd65_0dfb_9f2b],
    [0xf78d_3397_80cf_5249, 0x4fd6_8930_f61b_9c47],
    [0x53af_8ae0_1cac_32c3, 0x20f6_c3dc_8d28_e276],
    [0x84ef_55a6_f80c_9562, 0x35b0_0696_183e_bf00],
    [0x14cd_ec93_6685_3159, 0x2ba8_eb57_edd9_23f9],
];

/// Loci behind the largest position, where the positions of Java wrap around. The expected
/// loci and errors were written down by a program that uses HTSJDK 5.0.0.
#[test]
fn loci_go_on_behind_the_largest_position() {
    let index = |i: i32, n| {
        format!("! java.lang.IndexOutOfBoundsException: Index {i} out of bounds for length {n}\n")
    };
    let memory = || "! java.lang.OutOfMemoryError: Java heap space\n".to_owned();
    // Reads, loci with indels, and the error of the other iterator
    let cases = [
        (
            &[(i32::MAX - 1, "2M1D2M")][..],
            "0:-2147483648 1 Dr0+1\n0:-2147483647 1 r0+2\n0:-2147483646 1 r0+3\n".to_owned(),
            index(2, 1),
        ),
        (
            &[(i32::MAX - 1, "4M"), (i32::MAX, "2M")],
            "0:-2147483648 2 r0+2 r1+1\n0:-2147483647 1 r0+3\n".to_owned(),
            index(4, 1),
        ),
        (
            &[(i32::MAX, "3M"), (5, "3M")],
            index(-2_147_483_642, 3),
            memory(),
        ),
        (&[(i32::MAX - 3, "3M")], String::new(), memory()),
    ];
    let mut options = Options {
        quality: None,
        mapping_quality: None,
        most_reads: None,
        all_vendor_qualities: true,
        uncovered: false,
        indels: true,
        filters: true,
    };
    for (reads, loci, error) in cases {
        let mut sam = header("coordinate", 1);
        for (i, (start, cigar)) in reads.iter().enumerate() {
            let bases = if cigar.contains('3') { 3 } else { 4 };
            let bases = if *cigar == "2M" { 2 } else { bases };
            let (bases, scores) = (&"ACGT"[..bases], &"IIII"[..bases]);
            writeln!(
                sam,
                "r{i}\t0\tc0\t{start}\t60\t{cigar}\t*\t0\t0\t{bases}\t{scores}"
            )
            .unwrap();
        }
        options.uncovered = false;
        options.indels = true;
        let mut reader = open(&sam);
        let iterator = SamLocusIterator::withOptions(&mut *reader, None, false);
        let found = traverse!(iterator, &options, None, show::<LocusInfo>);
        assert_eq!(found, loci, "{reads:?}");
        options.uncovered = true;
        options.indels = false;
        let mut reader = open(&sam);
        let iterator = EdgeReadIterator::withOptions(&mut *reader, None, false);
        let found = traverse!(iterator, &options, None, show::<AbstractLocusInfo<_>>);
        assert!(found.ends_with(&error), "{reads:?}: {found}");
    }
}

/// EQH-DEFER-COUNTS: a counter that keeps reads for itself and hands them back at any read ends
/// with the counts of the plain counter, also where the positions wrap around.
#[test]
fn deferred_reads_are_counted_once() {
    type LateReads = crate::htsjdk::samtools::util::CountedLocus<Late>;
    fn direct(locus: &CountedReads, text: &mut String) {
        let place = (locus.getSequenceIndex(), locus.getPosition());
        writeln!(
            text,
            "{}:{} {} {:?}",
            place.0,
            place.1,
            locus.size(),
            locus.counts()
        )
        .unwrap();
    }
    let mut random = Random::new(3);
    let calls = Rc::new(RefCell::new([0; 2]));
    let (behind, kept) = (Cell::new(0), Cell::new(0));
    for round in 0..rounds(300) {
        let mut case = case(&mut random);
        let wide = random.one_in(3);
        if wide {
            case.sam = header("coordinate", 1);
            let mut starts = random.many(12, |random| i32::MAX - random.below(40) as i32);
            starts.sort_unstable();
            for (i, start) in starts.into_iter().enumerate() {
                case.sam += &read(&mut random, i, 0, start, false);
            }
            case.intervals = None;
        }
        let options = Options {
            quality: Some(0),
            indels: false,
            uncovered: case.options.uncovered && !wide,
            ..case.options
        };
        let list = case.intervals.as_ref();
        let list = list.map(|text| IntervalList::fromReader(text.as_bytes()).unwrap());
        let list = list.as_ref();
        let mut reader = open(&case.sam);
        let iterator =
            CountingLocusIterator::withCounter(&mut *reader, list, false, Reads::default());
        let expected = traverse!(iterator, &options, None, direct);

        let own = Table::default();
        let counter = Late {
            own: Rc::clone(&own),
            pending: Vec::new(),
            direct: false,
            random: Random::new(round as u64),
            calls: Rc::clone(&calls),
        };
        let mut reader = open(&case.sam);
        let iterator = CountingLocusIterator::withCounter(&mut *reader, list, false, counter);
        let found = traverse!(
            iterator,
            &options,
            None,
            |locus: &LateReads, text: &mut String| {
                let (place, size) = (locus.getPosition(), locus.size());
                let own = own.borrow();
                // An uncovered locus can lie on the sequence before.
                let counts = match locus.counts().is_empty() && size > 0 {
                    true => own[&place].clone(),
                    false => locus.counts().clone(),
                };
                kept.set(kept.get() + usize::from(locus.counts().is_empty() && size > 0));
                behind.set(behind.get() + usize::from(place < 0));
                writeln!(
                    text,
                    "{}:{place} {size} {counts:?}",
                    locus.getSequenceIndex()
                )
                .unwrap();
            }
        );
        for (a, b) in found.lines().zip(expected.lines()) {
            assert_eq!(a, b, "round {round}: {case:?}");
        }
        assert_eq!(found, expected, "round {round}: {case:?}");
    }
    let [deferred, resumed] = *calls.borrow();
    assert!(deferred > 100 && resumed > 30 && behind.get() > 100 && kept.get() > 1000);
}
