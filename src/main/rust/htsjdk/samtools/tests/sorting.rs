//! Sorts of records: EQH-SORT-KEYS, EQH-SORTED-RUNS and EQH-EQUAL-RECORDS.
//! The tests use only what callers of a writer or of a collection use.
use super::encoded_records::output;
use super::frames::{header, number, Frame, Item, List, Style};
use crate::htsjdk::samtools::util::parallelism::{java_processors, request};
use crate::htsjdk::samtools::util::{
    Interval, IntervalList, SortingCollection, SortingCollectionCodec, SortingError,
};
use crate::htsjdk::samtools::{
    BAMRecordCodec, QueryInterval, SAMFileHeader, SAMFileWriterImpl, SAMRecord,
    SAMRecordComparator, SAMRecordQueryNameComparator, SAMSequenceDictionary, SAMSequenceRecord,
    SAMTagValue, SAMWriterError, SAMWriterSink, SortOrder, ValidationStringency,
};
use crate::testing::{rounds, Random};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

/// A directory for temporary files, which have to be gone at the end.
struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("sorting-{}-{count}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn remove(self) {
        std::fs::remove_dir(self.0).expect("the directory is empty");
    }
}

/// `Arrays.parallelSort` keeps the order of equal elements up to this length.
const STABLE: usize = 8192;

/// The order of one run. For a long one it is that of a collection without any shortcut.
fn order_of_run<K: Ord>(keys: &[K], run: &[usize]) -> Vec<usize> {
    let mut order = run.to_vec();
    if run.len() <= STABLE || java_processors() <= 2 {
        order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
        return order;
    }
    let compare = |a: &usize, b: &usize| keys[*a].cmp(&keys[*b]) as i32;
    let directory = [std::env::temp_dir()];
    let mut rows =
        SortingCollection::newInstanceFromPaths(NoFiles, compare, i32::MAX, directory).unwrap();
    for &i in run {
        rows.add(i).unwrap();
    }
    let sorted: Result<_, _> = rows.iterator().unwrap().collect();
    sorted.unwrap()
}
#[derive(Clone)]
struct NoFiles;
impl SortingCollectionCodec<usize> for NoFiles {
    fn encode(&mut self, _: &usize, _: &mut dyn Write) -> io::Result<()> {
        unreachable!()
    }
    fn decode(&mut self, _: &mut dyn Read) -> io::Result<Option<usize>> {
        unreachable!()
    }
}

/// Runs of `limit` additions. Of two equal records that of the earlier run comes first.
fn order_of_runs<K: Ord>(keys: &[K], limit: usize) -> Vec<usize> {
    let all: Vec<usize> = (0..keys.len()).collect();
    let runs = all.chunks(limit).flat_map(|run| order_of_run(keys, run));
    let mut order: Vec<_> = runs.collect();
    order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
    order
}

/// What the comparators of HTSJDK compare, first to last.
type SortKey = (Vec<i64>, Vec<u8>, Vec<i64>);

fn coordinate_key(frame: &Frame) -> SortKey {
    let reverse = i64::from(frame.flags & 16);
    let place = match frame.reference {
        -1 => vec![1, 0, 0, reverse],
        n => vec![0, n.into(), i64::from(frame.start) + 1, reverse],
    };
    let rest = [
        frame.flags.into(),
        frame.mapq.into(),
        frame.mate.into(),
        i64::from(frame.mate_start.wrapping_add(1)),
        frame.insert.into(),
    ];
    (place, frame.name.clone(), rest.into())
}

fn name_key(frame: &Frame, hit: Option<i64>) -> SortKey {
    let has = |bit: u16| i64::from(frame.flags & bit != 0);
    let pair = match (has(1), has(64), has(128)) {
        (0, ..) => 3,
        (_, 1, 0) => 0,
        // It comes after each first and before each second one.
        (_, 1, _) => 1,
        _ => 2,
    };
    // A record without HI comes before all others.
    let hit = hit.unwrap_or(i64::MIN);
    let rest = vec![pair, has(16), has(256), has(2048), hit];
    (Vec::new(), frame.name.clone(), rest)
}

#[derive(Clone, Debug)]
enum Hit {
    None,
    Number(i64),
    /// The comparator cannot read it.
    Text,
}

/// Alignments of a few places and names, so that many of them are equal.
/// `unreadable`: one record has an HI that is no number, and another is equal to it up to HI.
fn crowd(
    random: &mut Random,
    order: SortOrder,
    count: usize,
    spilled: bool,
    unreadable: bool,
) -> Vec<(Frame, Hit)> {
    let common = vec![b'r'; random.pick(&[0, 1, 11, 12, 13, 30])];
    let ends: [&[u8]; 12] = [
        b"",
        b"\0",
        b"\0\0",
        b"1",
        b"10",
        b"1\0",
        b"B",
        b"a",
        b"abcdefghijkl",
        b"abcdefghijkl\0",
        b"abcdefghijklm",
        b"abcdefghijkln",
    ];
    let mut names: Vec<_> = (0..1 + random.below(ends.len()))
        .map(|_| [common.as_slice(), random.pick(&ends)].concat())
        .collect();
    if random.one_in(8) {
        names.push(b"r\xe9".to_vec());
    }
    // The differences of these starts are no larger than an int.
    let starts: &[i32] = match random.below(4) {
        0 => &[-1000, -3, -2, -1, 0, 7],
        // The encoder refuses a place that has no bin.
        _ if spilled => &[-1, 0, 1, 70_000, 500_000_000],
        _ => &[-1, 0, 1, 70_000, i32::MAX - 1],
    };
    let flags: &[u16] = match order {
        SortOrder::coordinate => &[0, 4, 16, 1024, 65, 129, 83, 2064, 0xffff],
        _ => &[
            0, 16, 64, 128, 256, 65, 129, 65, 129, 81, 145, 321, 385, 2113, 2177, 1089,
        ],
    };
    let ends = [i32::MIN, -2, -1, 0, 4, i32::MAX];
    // Places with one or two records each
    let spread = random.one_in(3);
    let style = if count < 100 {
        Style::Any
    } else {
        Style::Simple
    };
    let bodies: Vec<_> = (0..count.min(300)).map(|_| random.frame(style)).collect();
    let kinds = random.pick(&[2, 5, 40, 1000]);
    let mut all: Vec<(Frame, Hit)> = Vec::new();
    for i in 0..count {
        let mut frame = bodies[i % bodies.len()].clone();
        frame.name = names[random.below(names.len())].clone();
        frame.reference = random.pick(&[-1, 0, 1, 1, 3]);
        frame.start = if spread {
            random.below(count) as i32
        } else {
            random.pick(starts)
        };
        frame.flags = random.pick(flags);
        frame.mapq = random.pick(&[0, 60, 60, 255]);
        frame.mate = random.pick(&[-1, 0, 1]);
        (frame.mate_start, frame.insert) = (random.pick(&ends), random.pick(&ends));
        let mut hit = match random.below(4) {
            0 => Hit::Number(random.pick(&[-1, 0, 1, 2, 300, i64::from(i32::MAX)])),
            _ => Hit::None,
        };
        if i > 0 && random.one_in(2) {
            let (other, same) = &all[random.below(i)];
            let parts = (frame.cigar, frame.length, frame.bases, frame.quals);
            frame = other.clone();
            (frame.cigar, frame.length, frame.bases, frame.quals) = parts;
            hit = same.clone();
        }
        if i >= kinds && count > STABLE {
            // Many equal records, since only their order tells the ways to sort a long run apart
            let (like, same) = &all[random.below(kinds)];
            let body = std::mem::replace(&mut frame, like.clone());
            (frame.length, frame.bases, frame.quals) = (body.length, body.bases, body.quals);
            (frame.cigar, hit) = (body.cigar, same.clone());
        }
        all.push((frame, hit));
    }
    if unreadable {
        let at = random.below(count - 1);
        all[at + 1] = all[at].clone();
        all[at].1 = Hit::Text;
    }
    if order == SortOrder::queryname && count > 0 {
        let at = random.below(count);
        match random.below(12) {
            0 => all[at].1 = Hit::Text,
            // Only one record can be the first and the second of its pair: two of them
            // would each come before the other.
            1 => all[at].0.flags = 193,
            _ => (),
        }
    }
    match random.below(4) {
        0 | 1 => all.sort_by_key(|(frame, _)| (frame.reference as u32, frame.start)),
        2 => all.sort_by_key(|(frame, _)| coordinate_key(frame)),
        _ => (),
    }
    for (i, (frame, hit)) in all.iter_mut().enumerate() {
        let mut tags = List::default();
        match hit {
            Hit::None => (),
            Hit::Number(n) => {
                tags.insert(number(*b"HI"), Item::Int(*n));
            }
            Hit::Text => {
                tags.insert(number(*b"HI"), Item::Text(b"1".to_vec()));
            }
        }
        tags.insert(number(*b"XI"), Item::Int(i as i64));
        frame.tags = tags.write();
    }
    all
}

/// Takes the records and tells their numbers.
#[derive(Default)]
struct Sink(Vec<SAMRecord>);
impl SAMWriterSink for Sink {
    fn writeAlignment(&mut self, record: &mut SAMRecord) -> Result<(), SAMWriterError> {
        self.0.push(record.clone());
        Ok(())
    }
    fn writeHeader(&mut self, _: &str) -> Result<(), SAMWriterError> {
        Ok(())
    }
    fn finish(&mut self) -> Result<(), SAMWriterError> {
        Ok(())
    }
    fn getFilename(&self) -> Option<&str> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// The writer of a text file.
    Text,
    Bam,
    /// A writer after `prepare_mate_spills`
    Mates,
    /// A collection after `use_query_name_run_order`
    Collection,
}

fn sort(
    way: Way,
    order: SortOrder,
    limit: usize,
    directory: &Directory,
    records: Vec<SAMRecord>,
) -> Result<Vec<SAMRecord>, String> {
    if way == Way::Collection {
        // A comparator that several threads can use
        let failed = AtomicBool::new(false);
        let compare = |a: &SAMRecord, b: &SAMRecord| {
            let result = SAMRecordQueryNameComparator.compare(a, b);
            result.unwrap_or_else(|_| {
                failed.store(true, Relaxed);
                0
            })
        };
        let codec = BAMRecordCodec::new(header());
        let paths = [&directory.0];
        let mut rows =
            SortingCollection::newInstanceFromPaths(codec, compare, limit as i32, paths).unwrap();
        rows.use_query_name_run_order();
        for record in records {
            rows.add(record).unwrap();
        }
        let sorted: Result<Vec<_>, _> = rows.iterator().unwrap().collect();
        rows.cleanup();
        return match failed.load(Relaxed) {
            true => Err("a comparison has failed".to_owned()),
            false => Ok(sorted.unwrap()),
        };
    }
    let mut writer = match way {
        Way::Text => SAMFileWriterImpl::withSink(Sink::default()),
        _ => SAMFileWriterImpl::with_bam_sink(Sink::default()),
    };
    writer.setSortOrder(order, false).unwrap();
    writer.setMaxRecordsInRam(limit as i32).unwrap();
    writer.setTempDirectory(Some(&directory.0));
    writer.setSharedHeader(header()).unwrap();
    if way == Way::Mates {
        writer.prepare_mate_spills();
    }
    let added = records
        .into_iter()
        .try_for_each(|record| writer.addAlignment(record));
    let closed = writer.close();
    added.and(closed).map_err(|e| e.to_string())?;
    Ok(std::mem::take(&mut writer.getWriter().0))
}

const COORDINATE: [(SortOrder, Way); 3] = [
    (SortOrder::coordinate, Way::Mates),
    (SortOrder::coordinate, Way::Bam),
    (SortOrder::coordinate, Way::Text),
];
const NAME: [(SortOrder, Way); 3] = [
    (SortOrder::queryname, Way::Collection),
    (SortOrder::queryname, Way::Bam),
    (SortOrder::queryname, Way::Text),
];

/// What a comparison has met
#[derive(Default)]
struct Seen {
    /// Several runs were merged.
    merged: bool,
    /// Equal records are not in the order of their addition.
    reordered: bool,
}

fn compare_with_keys(
    random: &mut Random,
    (order, way): (SortOrder, Way),
    count: usize,
    limit: usize,
    unreadable: bool,
) -> Seen {
    let header = header();
    let directory = Directory::new();
    let what = format!("{order:?} {way:?} {count} {limit}");
    let all = crowd(random, order, count, count > limit, unreadable);
    let mut records = Vec::new();
    for (frame, _) in &all {
        let record = BAMRecordCodec::new(header.clone()).decodeFrom(frame.bytes().as_slice());
        let mut record = record.unwrap().unwrap().intoReaderRecord().unwrap();
        if random.one_in(4) {
            // Without the encoded form
            record
                .setAttribute(number(*b"~~"), SAMTagValue::from("x"))
                .unwrap();
        }
        records.push(record);
    }
    let keys: Vec<_> = all
        .iter()
        .map(|(frame, hit)| match (order, hit) {
            (SortOrder::coordinate, _) => coordinate_key(frame),
            (_, Hit::Number(n)) => name_key(frame, Some(*n)),
            (_, _) => name_key(frame, None),
        })
        .collect();
    let written: Vec<_> = records.iter().map(output).collect();
    let sorted = sort(way, order, limit, &directory, records);
    directory.remove();
    // The comparator reads HI if everything before it is equal.
    let unreadable = |hit: &Hit| order == SortOrder::queryname && matches!(hit, Hit::Text);
    if let Some(bad) = all.iter().position(|(_, hit)| unreadable(hit)) {
        let before_hit = |key: &SortKey| (key.1.clone(), key.2[..4].to_vec());
        let same = |key: &&SortKey| before_hit(key) == before_hit(&keys[bad]);
        if keys.iter().filter(same).count() > 1 {
            assert!(sorted.is_err(), "{what}");
            return Seen::default();
        }
        if count > limit {
            // A merge can compare a record with itself.
            return Seen::default();
        }
    }
    let sorted = sorted.unwrap_or_else(|e| panic!("{e} {what}"));
    let index = |r: &SAMRecord| r.getIntegerAttribute(number(*b"XI")).unwrap().unwrap() as usize;
    let found: Vec<_> = sorted.iter().map(index).collect();
    let expected = order_of_runs(&keys, limit);
    if let Some(i) = (0..count.max(found.len())).find(|&i| found.get(i) != expected.get(i)) {
        let key = |list: &[usize]| list.get(i).map(|&n| (n, keys[n].clone()));
        panic!(
            "{what}: {:?} instead of {:?} at {i}",
            key(&found),
            key(&expected)
        );
    }
    for (record, &i) in sorted.iter().zip(&found) {
        assert!(output(record) == written[i], "{what} {:?}", all[i]);
    }
    let mut pairs = expected.windows(2);
    Seen {
        merged: count > limit,
        reordered: pairs.any(|pair| pair[0] > pair[1] && keys[pair[0]] == keys[pair[1]]),
    }
}

#[test]
fn records_are_sorted_like_by_their_comparators() {
    let mut random = Random::new(1);
    let (mut merged, mut all) = (0, 0);
    for i in 0..rounds(60) {
        if i % 10 == 0 {
            // With keys, and in memory
            let way = NAME[i / 10 % 3];
            compare_with_keys(&mut random, way, 200, 1000, true);
        }
        // Below 128 records there are no keys.
        let count = random.pick(&[0, 1, 2, 60, 127, 128, 129, 200, 300]);
        let limit = random.pick(&[1000, 1000, 1000, 128, 130, 50, 1]);
        let ways = random.pick(&[COORDINATE, NAME]);
        let way = random.pick(&ways);
        merged += usize::from(compare_with_keys(&mut random, way, count, limit, false).merged);
        all += 1;
    }
    assert!(merged > all / 10 && merged < all, "{merged} {all}");
}

/// Longer runs are sorted by several threads, with keys in other forms, and written by the pool.
fn compare_long_runs(seed: u64, ways: [(SortOrder, Way); 3]) {
    let mut random = Random::new(seed);
    let mut reordered = false;
    let mut i = 0;
    // Only a run in which equal records change places tells the ways to sort apart.
    while i < rounds(1) || (!reordered && java_processors() > 2) {
        assert!(i < 50.max(rounds(1)), "equal records never change places");
        // On three processors a run of 8192 or 9000 records is still sorted stably, but one of
        // 16,385 is not.
        let (count, limit) = match i {
            0..=9 if !reordered => (16_385, 20_000),
            _ => (
                random.pick(&[8192, 8193, 9000, 16_385, 20_000]),
                random.pick(&[8192, 8500, 16_385, 20_000]),
            ),
        };
        let seen = compare_with_keys(&mut random, ways[i % 3], count, limit, false);
        reordered |= seen.reordered;
        i += 1;
    }
}
#[test]
fn long_runs_are_sorted_like_by_the_coordinate_comparator() {
    compare_long_runs(2, COORDINATE);
}
#[test]
fn long_runs_are_sorted_like_by_the_name_comparator() {
    compare_long_runs(1, NAME);
}

#[derive(Clone, Debug, PartialEq)]
struct Row {
    key: u8,
    number: u32,
    from_file: bool,
}
#[derive(Clone)]
struct Rows;
impl SortingCollectionCodec<Row> for Rows {
    fn encode(&mut self, row: &Row, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(&[row.key])?;
        out.write_all(&row.number.to_le_bytes())
    }
    fn decode(&mut self, input: &mut dyn Read) -> io::Result<Option<Row>> {
        let mut key = [0];
        if input.read(&mut key)? == 0 {
            return Ok(None);
        }
        let mut number = [0; 4];
        input.read_exact(&mut number)?;
        let number = u32::from_le_bytes(number);
        Ok(Some(Row {
            key: key[0],
            number,
            from_file: true,
        }))
    }
}

/// Random calls of a collection against lists that are sorted and joined.
#[test]
fn a_collection_returns_its_runs_in_order() {
    let mut random = Random::new(3);
    let (mut merges, mut in_memory, mut reordered) = (0, 0, 0);
    for round in 0..rounds(400) {
        // From 32,768 records on, several threads sort a stable run.
        let long = round % 100 == 99;
        let most = if long { 36_000 } else { 300 };
        let count = if long {
            most - random.below(3000)
        } else {
            random.below(most)
        };
        let near = (count + random.below(3)).max(2) - 1;
        let limit = random.pick(&[1 + most / 100, 2 + most / 3, most, most, near]);
        let limit = match round % 400 {
            // Long enough for the pool to encode the records of a run
            99 => 2 + most / 3,
            199 | 299 | 399 => most,
            _ => limit,
        };
        let spills = if long {
            0
        } else {
            random.pick(&[0, 0, 0, 100])
        };
        let scale = random.pick(&[1, 255, i32::MAX / 255]);
        let kinds = if round % 400 == 299 {
            200
        } else {
            random.pick(&[1, 3, 200])
        };
        let directory = Directory::new();
        let compare = move |a: &Row, b: &Row| (i32::from(a.key) - i32::from(b.key)) * scale;
        let paths = [&directory.0];
        let mut rows =
            SortingCollection::newInstanceFromPaths(Rows, compare, limit as i32, paths).unwrap();
        // Each long round has another way to sort its runs.
        let by_key = round % 400 == 299;
        let stable = !by_key && (random.one_in(2) || round % 200 == 199);
        if stable {
            rows.parallel_stable_runs();
        }
        if by_key || !stable && random.one_in(3) {
            // A row without a key leaves its run to the comparator.
            let missing = if by_key {
                u32::MAX
            } else {
                random.below(2 * most) as u32
            };
            rows.sort_runs_by_key(move |row| (row.number != missing).then_some(row.key));
        }
        if random.one_in(2) || round % 400 == 99 {
            // It may leave a record to the codec, also after it has written something.
            rows.encode_in_pool(|row, out| {
                Rows.encode(row, out)?;
                Ok(row.number % 1000 != 999)
            });
        }
        let destructive = random.one_in(2);
        rows.setDestructiveIteration(destructive);
        let mut runs: Vec<Vec<Row>> = Vec::new();
        let mut run = Vec::new();
        for number in 0..count as u32 {
            let key = random.below(kinds) as u8;
            let row = Row {
                key,
                number,
                from_file: false,
            };
            if run.len() == limit {
                runs.push(std::mem::take(&mut run));
            }
            run.push(row.clone());
            rows.add(row).unwrap();
            if spills > 0 && random.one_in(spills) {
                rows.spillToDisk().unwrap();
                runs.push(std::mem::take(&mut run));
            }
        }
        let keep = |row: &Row| row.number % 3 != 1;
        match random.below(4) {
            0 => rows.doneAdding().unwrap(),
            1 => {
                rows.doneAdding().unwrap();
                rows.retain_in_memory(|all| {
                    assert_eq!(all, run);
                    Some(keep)
                });
                if runs.is_empty() {
                    run.retain(keep);
                }
            }
            2 if runs.is_empty() => {
                rows.doneAdding().unwrap();
                rows.spillToDisk().unwrap();
                runs.push(std::mem::take(&mut run));
            }
            _ => (),
        }
        let from_file = !runs.is_empty();
        if !run.is_empty() {
            runs.push(run);
        }
        let mut expected: Vec<Row> = Vec::new();
        for run in runs {
            if stable {
                let mut run = run;
                run.sort_by_key(|row| row.key);
                expected.extend(run);
            } else {
                let keys: Vec<_> = run.iter().map(|row| row.key).collect();
                let all: Vec<_> = (0..run.len()).collect();
                let order = order_of_run(&keys, &all);
                let moved = |pair: &[usize]| pair[0] > pair[1] && keys[pair[0]] == keys[pair[1]];
                reordered += usize::from(by_key && order.windows(2).any(moved));
                expected.extend(order.iter().map(|&i| run[i].clone()));
            }
        }
        expected.sort_by_key(|row| row.key);
        expected
            .iter_mut()
            .for_each(|row| row.from_file = from_file);
        let times = if from_file || !destructive { 2 } else { 1 };
        for _ in 0..times {
            let mut found = Vec::new();
            let mut iterator = rows.iterator().unwrap();
            while iterator.hasNext() {
                found.push(iterator.nextOrError().unwrap());
            }
            assert!(
                found == expected,
                "{count} {limit} {spills} {kinds} {stable} {from_file}"
            );
            if !from_file && !stable {
                // As in Java, each iterator sorts what the last one has left.
                let keys: Vec<_> = expected.iter().map(|row| row.key).collect();
                let all: Vec<_> = (0..keys.len()).collect();
                let order = order_of_run(&keys, &all);
                expected = order.iter().map(|&i| expected[i].clone()).collect();
            }
        }
        if from_file {
            merges += 1;
        } else {
            in_memory += 1;
        }
        rows.cleanup();
        directory.remove();
    }
    assert!(merges > 100 && in_memory > 100, "{merges} {in_memory}");
    // Two processors have a stable sort in Java.
    assert!(reordered > 0 || java_processors() < 3);
}

const THREADS: &str = "THREADS_OF_THE_SORTING_TEST";

/// The test runs itself again with one thread.
#[test]
fn equal_records_have_one_order_for_any_number_of_threads() {
    let child = std::env::var(THREADS).ok();
    if let Some(threads) = &child {
        request(threads.parse().unwrap());
    }
    let mut random = Random::new(4);
    let mut digest = 0_u64;
    for _ in 0..rounds(1) {
        for count in [0, 1, 2, 31, 33, 1000, 8191, 8192, 8193, 12_345, 40_000] {
            let kinds = random.pick(&[1, 2, 50, 5000]);
            let keys: Vec<_> = (0..count).map(|_| random.below(kinds)).collect();
            let order = {
                let compare = |a: &usize, b: &usize| keys[*a].cmp(&keys[*b]) as i32;
                let paths = [std::env::temp_dir()];
                let rows =
                    SortingCollection::newInstanceFromPaths(NoFiles, compare, 1 << 30, paths);
                let mut rows = rows.unwrap();
                (0..count).for_each(|i| rows.add(i).unwrap());
                let order: Result<Vec<_>, _> = rows.iterator().unwrap().collect();
                order.unwrap()
            };
            let ascending = |pair: &[usize]| {
                let (a, b) = (pair[0], pair[1]);
                let stable = count <= STABLE || java_processors() <= 2;
                keys[a] < keys[b] || (keys[a] == keys[b] && (a < b || !stable))
            };
            assert!(order.windows(2).all(ascending), "{count} {kinds}");
            let mut seen = order.clone();
            seen.sort_unstable();
            assert!(seen.into_iter().eq(0..count), "{count} {kinds}");
            for i in order {
                digest = digest.rotate_left(5).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ i as u64;
            }
        }
    }
    if child.is_some() {
        println!("digest {digest}.");
        return;
    }
    for threads in ["1", "3"] {
        let mut test = std::process::Command::new(std::env::current_exe().unwrap());
        let name = "equal_records_have_one_order_for_any_number_of_threads";
        test.args([name, "--nocapture"]).env(THREADS, threads);
        let result = test.output().unwrap();
        let text = String::from_utf8_lossy(&result.stdout);
        assert!(
            text.contains(&format!("digest {digest}.")),
            "{threads}: {text}"
        );
    }
}

/// What a sort says about the CIGARs of its records, which nobody has asked for before. The texts
/// of LENIENT go to the standard error, so another process does it.
#[test]
fn messages_of_a_sort_do_not_depend_on_threads() {
    const THREADS: &str = "RUHTSJDK_TEST_SORT_MESSAGES";
    const COUNT: usize = 20_000;
    if let Ok(threads) = std::env::var(THREADS) {
        assert!(request(threads.parse().unwrap()));
        // The second one is too long for the bins of an index, and this has a message, too.
        for length in [500_000_000, 600_000_000] {
            for first in [ValidationStringency::STRICT, ValidationStringency::LENIENT] {
                let mut header = SAMFileHeader::new();
                let sequence = SAMSequenceRecord::new("a", length).unwrap();
                header.addSequence(sequence).unwrap();
                header.setSortOrder(SortOrder::coordinate);
                let header = Arc::new(header);
                let directory = Directory::new();
                let mut writer = SAMFileWriterImpl::with_bam_sink(Sink::default());
                writer.setSortOrder(SortOrder::coordinate, false).unwrap();
                writer.setMaxRecordsInRam(COUNT as i32).unwrap();
                writer.setTempDirectory(Some(&directory.0));
                writer.setSharedHeader(header.clone()).unwrap();
                let added = (0..=COUNT).try_for_each(|i| {
                    let mut record = SAMRecord::new(header.clone());
                    record.setReadName(format!("r{i}").as_str());
                    record.setReferenceName("a").unwrap();
                    record.setAlignmentStart(i as i32 + 1);
                    record.setReadString("ACG");
                    record.setValidationStringency(match i {
                        0 => first,
                        _ => ValidationStringency::LENIENT,
                    });
                    let bad = i.is_multiple_of(128);
                    record.setCigarString(if bad { "1M1S1M" } else { "3M" });
                    writer.addAlignment(record)
                });
                let result = added.map_err(|e| e.to_string());
                crate::err_println!("{length} {first:?}: {result:?}");
                if result.is_ok() {
                    writer.close().unwrap();
                }
                drop(writer);
                directory.remove();
            }
        }
        return;
    }
    let messages = |threads: &str| {
        let mut test = std::process::Command::new(std::env::current_exe().unwrap());
        let name = "messages_of_a_sort_do_not_depend_on_threads";
        test.args([name, "--nocapture"]).env(THREADS, threads);
        let result = test.output().unwrap();
        let text = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{threads}: {text}");
        // Before the text of a warning is the time.
        let lines = text.lines().filter_map(|line| line.rsplit('\t').next());
        lines.map(str::to_owned).collect::<Vec<_>>()
    };
    let one = messages("1");
    let named = |line: &String| {
        let name = line.split("Read name r").nth(1)?;
        name.split(',').next()?.parse().ok()
    };
    let names: Vec<usize> = one.iter().filter_map(named).collect();
    // If the first record fails, nobody reads the others.
    let sorts = [0..1, 0..COUNT + 1, 0..1, 0..COUNT + 1];
    let expected = sorts.into_iter().flat_map(|sort| sort.step_by(128));
    assert!(names.into_iter().eq(expected), "{one:?}");
    let far = |line: &&String| line.contains("Reference length is too large");
    assert_eq!(one.iter().filter(far).count(), 1);
    for threads in ["2", "4", "8"] {
        assert!(messages(threads) == one, "{threads}");
    }
}

/// Keys below 8 are ordered. From 8 on, each of the three residues is before the next one.
fn contradiction(a: &Row, b: &Row) -> i32 {
    let (a, b) = (i32::from(a.key), i32::from(b.key));
    match (a - b + 24) % 3 {
        2 if a >= 8 && b >= 8 => -1,
        difference if a >= 8 && b >= 8 => difference,
        _ => (a > b) as i32 - (a < b) as i32,
    }
}

/// Hashes of the numbers of the rows that `SortingCollection` of HTSJDK 5.0.0 returned on Java 17 for
/// 30, 300 and 1500 rows of 9, 11 and 16 keys. None: "Comparison method violates its general
/// contract!".
#[rustfmt::skip]
const ORDERS: [[Option<i32>; 9]; 6] = [
    [Some(2135595119), Some(1111637725), Some(933115499), Some(1340689954), Some(-637317058), Some(-475726740), Some(1598398408), Some(1854193436), Some(253481702)],
    [Some(1459784745), Some(-128946543), Some(1061512651), Some(-1250119048), Some(-1312793366), Some(-2072674998), Some(1718126142), Some(-900407032), Some(1586457130)],
    [Some(1324244585), Some(577360883), Some(52085517), Some(1674042620), Some(1435795370), Some(873686758), Some(339490324), Some(-1441789392), Some(-2004656516)],
    [Some(-391422741), Some(-1219820739), Some(-1494169353), Some(1307797240), Some(-1670235792), Some(-476405844), Some(-929141644), Some(-408269128), Some(-1201390096)],
    [Some(1054832643), Some(-466859083), Some(-1194331573), Some(-1191536420), None, Some(294118540), Some(1937010742), None, None],
    [Some(-986313955), Some(1319522569), Some(-471673837), Some(-826740136), Some(-1951121018), Some(-1861520492), Some(1461163706), Some(375291310), None],
];

#[test]
fn a_comparator_that_contradicts_itself_has_the_order_of_java() {
    let mut state = 1u32;
    for (limit, orders) in [2, 3, 7, 31, 64, 200].into_iter().zip(ORDERS) {
        for (i, expected) in orders.into_iter().enumerate() {
            let (count, kinds) = ([30, 300, 1500][i / 3], [9, 11, 16][i % 3]);
            let directory = Directory::new();
            let paths = [&directory.0];
            let rows = SortingCollection::newInstanceFromPaths(Rows, contradiction, limit, paths);
            let mut rows = rows.unwrap().withJava17RunSort();
            let all: Vec<_> = (0..count)
                .map(|number| {
                    state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    Row {
                        key: ((state >> 16) % kinds) as u8,
                        number,
                        from_file: false,
                    }
                })
                .collect();
            let order = || {
                for row in all {
                    rows.add(row)?;
                }
                let mut hash = 0i32;
                let mut iterator = rows.iterator()?;
                while iterator.hasNext() {
                    let number = iterator.nextOrError()?.number as i32;
                    hash = hash.wrapping_mul(31).wrapping_add(number);
                }
                Ok::<_, SortingError>(hash)
            };
            match order() {
                Ok(hash) => assert_eq!(Some(hash), expected, "{limit} {count} {kinds}"),
                Err(SortingError::IllegalArgumentException(message)) => {
                    assert_eq!(expected, None, "{limit} {count} {kinds}");
                    assert_eq!(message, "Comparison method violates its general contract!");
                }
                Err(error) => panic!("{error}"),
            }
            rows.cleanup();
            directory.remove();
        }
    }
}

/// The start of a record and its number.
type Start = (i32, u32);
#[derive(Clone)]
struct Starts;
impl SortingCollectionCodec<Start> for Starts {
    fn encode(&mut self, record: &Start, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(&record.0.to_le_bytes())?;
        out.write_all(&record.1.to_le_bytes())
    }
    fn decode(&mut self, input: &mut dyn Read) -> io::Result<Option<Start>> {
        let mut bytes = Vec::new();
        input.take(8).read_to_end(&mut bytes)?;
        let Ok(bytes) = <[u8; 8]>::try_from(bytes) else {
            return Ok(None);
        };
        let [start, number] = [0, 4].map(|i| [0, 1, 2, 3].map(|j| bytes[i + j]));
        Ok(Some((
            i32::from_le_bytes(start),
            u32::from_le_bytes(number),
        )))
    }
}

/// Differences of starts overflow only if a start is negative. The sorts that look for one give
/// the order, or the failure, of the sort that checks every run.
#[test]
fn a_run_without_a_suspect_record_needs_no_checked_sort() {
    type Rows = SortingCollection<Start, Starts, fn(&Start, &Start) -> i32>;
    let compare = |a: &Start, b: &Start| a.0.wrapping_sub(b.0);
    let order = |all: &[Start], limit, select: fn(Rows) -> Rows| {
        let directory = Directory::new();
        let paths = [&directory.0];
        let rows = SortingCollection::newInstanceFromPaths(Starts, compare as _, limit, paths);
        let mut rows = select(rows.unwrap());
        let mut sorted = || {
            for record in all {
                rows.add(*record)?;
            }
            let mut iterator = rows.iterator()?;
            let mut order = Vec::new();
            while iterator.hasNext() {
                order.push(iterator.nextOrError()?);
            }
            Ok::<_, SortingError>(order)
        };
        let sorted = sorted().map_err(|error| error.to_string());
        rows.cleanup();
        directory.remove();
        sorted
    };
    let mut random = Random::new(5);
    let (mut late, mut contradictions, mut failures) = (0, 0, 0);
    for round in 0..rounds(200) {
        let count = random.pick(&[30, 200, 600]);
        let limit = random.pick(&[17, 60, 1000]);
        let first = random.below(count);
        let all: Vec<Start> = (0..count)
            .map(|number| {
                let start = 1 + 50_000_000 * random.below(40) as i32;
                let negative = number >= first && random.below(4) == 0;
                (if negative { -start } else { start }, number as u32)
            })
            .collect();
        let expected = order(&all, limit, |rows| rows.withJava17RunSort());
        let found = order(&all, limit, |rows| rows.withJava17RunSortIf(|r| r.0 < 0));
        assert_eq!(found, expected, "round {round}: {count} {limit} {first}");
        let found = order(&all, limit, |rows| {
            rows.withJava17KeySortIf(|r| r.0 < 0, |r| r.0, |a, b| a.wrapping_sub(*b))
        });
        assert_eq!(found, expected, "round {round}: {count} {limit} {first}");
        late += usize::from(first > limit as usize && limit < 1000);
        match expected {
            Ok(order) => contradictions += usize::from(!order.is_sorted()),
            Err(message) => {
                assert!(message.contains("Comparison method violates its general contract!"));
                failures += 1;
            }
        }
    }
    assert!(
        late > 20 && contradictions > 50 && failures > 5,
        "{late} {contradictions} {failures}"
    );
}

/// A position, and about one of `share` negative.
fn position(next: &mut impl FnMut(i32) -> i32, share: i32) -> i32 {
    let position = 1 + next(32768) * 65521 % 2_147_483_629;
    let negative = match share {
        0 => false,
        share => next(share) == 0,
    };
    if negative {
        -position
    } else {
        position
    }
}

/// Differences of positions 2^31 or more apart overflow. The expected values are those of
/// `QueryInterval.optimizeIntervals` and `IntervalList.sorted` of HTSJDK 5.0.0 on Java 17 for the
/// same intervals, and `None` where they refuse them.
#[test]
fn intervals_far_apart_have_the_order_of_java() {
    const QUERY: [Option<i32>; 12] = [
        Some(-2080324620),
        Some(1679102456),
        Some(636444082),
        Some(-965205154),
        Some(1880640794),
        Some(-2095363946),
        Some(-1718548309),
        None,
        Some(1315504711),
        Some(1565913591),
        Some(-1780120976),
        Some(1265822722),
    ];
    const LIST: [Option<i32>; 12] = [
        Some(1876930),
        Some(-1753631688),
        Some(947269862),
        Some(1295497124),
        Some(3785380),
        Some(59289972),
        Some(-262878396),
        None,
        Some(1879720),
        Some(-1323231840),
        Some(184812276),
        Some(-2092761372),
    ];
    let refused = |message: String| {
        assert_eq!(message, "Comparison method violates its general contract!");
    };
    let mut state = 1i32;
    let mut next = |limit: i32| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (state as u32 >> 16) as i32 % limit
    };
    let mut dictionary = SAMSequenceDictionary::new();
    for name in ["a", "b"] {
        dictionary
            .addSequence(SAMSequenceRecord::new(name, i32::MAX).unwrap())
            .unwrap();
    }
    let header = SAMFileHeader::withSequenceDictionary(dictionary);
    let sizes = [0, 40, 2].map(|share| [5, 40, 300, 3000].map(|count| (share, count)));
    for (round, (share, count)) in sizes.into_iter().flatten().enumerate() {
        let mut query = Vec::new();
        let mut list = IntervalList::new(header.duplicate());
        for i in 0..count {
            let reference = i32::from(next(8) == 0);
            let start = position(&mut next, share);
            let end = if next(16) == 0 { 0 } else { start + 9 };
            query.push(QueryInterval::new(reference, start, end).unwrap());
            let contig = ["a", "b"][reference as usize];
            let (negative, name) = (next(2) == 0, format!("n{i}"));
            let interval =
                Interval::withStrandAndName(contig, start, start + 9, negative, Some(&name));
            list.add(interval).unwrap();
        }
        let hash = |values: &mut dyn Iterator<Item = i32>| {
            values.fold(0i32, |hash, value| {
                hash.wrapping_mul(31).wrapping_add(value)
            })
        };
        let merged = QueryInterval::optimizeIntervals(&mut query)
            .map_err(refused)
            .ok();
        let found = merged.map(|merged| {
            let fields = |i: &QueryInterval| [i.referenceIndex, i.start, i.end];
            hash(
                &mut merged
                    .iter()
                    .flat_map(fields)
                    .chain(query.iter().map(|i| i.start)),
            )
        });
        assert_eq!(found, QUERY[round], "query {share} {count}");
        let sorted = list.sorted().map_err(refused).ok();
        let number = |i: &Interval| i.getName().unwrap()[1..].parse::<i32>().unwrap();
        let found = sorted.map(|list| hash(&mut list.getIntervals().iter().map(number)));
        assert_eq!(found, LIST[round], "list {share} {count}");
    }
}
