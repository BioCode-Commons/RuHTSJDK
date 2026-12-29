//! The pool of threads and what uses it: EQH-POOL, EQH-BGZF-POOL, EQH-INDEX-MARKS and
//! EQH-BLOCKS-AHEAD.
use crate::htsjdk::samtools::seekablestream::ByteArraySeekableStream;
use crate::htsjdk::samtools::util::parallelism::{reserve, Ordered};
use crate::htsjdk::samtools::util::{
    BlockCompressedFilePointerUtil as Pointer, BlockCompressedInputStream,
    BlockCompressedOutputStream, BlockCompressedStreamConstants as C,
};
use crate::htsjdk::variant::variantcontext::writer::{
    Options, SortingVariantContextWriter, VariantContextWriter, VariantContextWriterBuilder,
};
use crate::htsjdk::variant::variantcontext::{Allele, VariantContextBuilder};
use crate::htsjdk::variant::vcf::VCFHeader;
use crate::testing::{rounds, Random};
use flate2::read::MultiGzDecoder;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;

/// A job that has been submitted: its value, which it returns or panics with, and how often it ran
struct Expected {
    value: u64,
    panics: bool,
    runs: Arc<AtomicU32>,
}

/// Several threads with several streams each, made by one of `kinds`. The model runs each job when
/// it is submitted.
pub(super) fn use_streams(seed: u64, kinds: &[fn() -> Ordered<u64>]) -> (usize, usize) {
    let mut random = Random::new(seed);
    let (mut taken, mut panics) = (0, 0);
    for _ in 0..rounds(12) {
        let mut streams: Vec<(Ordered<u64>, VecDeque<Expected>)> = Vec::new();
        let new = |random: &mut Random| random.pick(kinds)();
        let count = 1 + random.below(4);
        streams.resize_with(count, || (new(&mut random), VecDeque::new()));
        let _reserved = random.one_in(3).then(|| reserve(random.below(10)));
        for step in 0..random.below(300) {
            let at = random.below(streams.len());
            let (stream, model) = &mut streams[at];
            match random.below(20) {
                0..=10 => {
                    let start = random.next();
                    let steps = random.pick(&[0, 0, 10, 3000]);
                    let work = move || (0..steps).fold(start, |a, b: u64| a ^ b.rotate_left(7));
                    let job = Expected {
                        value: work(),
                        panics: random.one_in(12),
                        runs: Arc::default(),
                    };
                    let (runs, fails) = (Arc::clone(&job.runs), job.panics);
                    stream.submit(move || {
                        runs.fetch_add(1, Relaxed);
                        match work() {
                            // Without a message on the standard error stream
                            value if fails => resume_unwind(Box::new(value)),
                            value => value,
                        }
                    });
                    model.push_back(job);
                }
                11..=16 => {
                    let result = catch_unwind(AssertUnwindSafe(|| stream.take()));
                    let result = result.map_err(|panic| *panic.downcast::<u64>().unwrap());
                    let job = model.pop_front();
                    let expected = match &job {
                        Some(job) if job.panics => Err(job.value),
                        job => Ok(job.as_ref().map(|job| job.value)),
                    };
                    assert_eq!(result, expected, "{seed} {step}");
                    assert!(job.is_none_or(|job| job.runs.load(Relaxed) == 1));
                    taken += 1;
                    panics += usize::from(result.is_err());
                }
                17 => {
                    let mut seen = Vec::new();
                    stream.visit(|value| seen.push(*value));
                    let model = model.iter().filter(|job| !job.panics);
                    assert!(seen.into_iter().eq(model.map(|job| job.value)));
                }
                18 => assert!(!model.is_empty() || !stream.is_ready()),
                // Jobs that have not started are never run.
                _ if random.one_in(5) => {
                    *stream = new(&mut random);
                    for job in std::mem::take(model) {
                        assert!(job.runs.load(Relaxed) <= 1);
                    }
                }
                _ => assert_eq!(
                    (stream.len(), stream.is_empty()),
                    (model.len(), model.is_empty())
                ),
            }
        }
    }
    (taken, panics)
}

#[test]
fn streams_of_jobs_return_what_a_loop_returns() {
    let users =
        [1, 2, 3, 4].map(|seed| std::thread::spawn(move || use_streams(seed, &[Ordered::new])));
    for user in users {
        let (taken, panics) = user.join().unwrap();
        assert!(taken > 200 && panics > 10, "{taken} {panics}");
    }
}

type Calls = Rc<RefCell<Vec<Vec<u8>>>>;

/// Keeps each call, takes at most `piece` bytes at once, is interrupted now and then if that is
/// little, and fails behind `limit` bytes. If it fails only `once`, it takes bytes again later.
struct Sink {
    calls: Calls,
    piece: usize,
    limit: usize,
    once: bool,
    count: usize,
}
impl Sink {
    fn unlimited(calls: &Calls) -> Self {
        Self {
            calls: Rc::clone(calls),
            piece: usize::MAX,
            limit: usize::MAX,
            once: false,
            count: 0,
        }
    }
}
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.count += 1;
        if self.piece < 1000 && self.count.is_multiple_of(5) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut calls = self.calls.borrow_mut();
        let free = self.limit - calls.iter().map(Vec::len).sum::<usize>();
        let n = bytes.len().min(free).min(self.piece);
        if n == 0 {
            if self.once {
                self.limit = usize::MAX;
            }
            return Err(io::Error::other("full"));
        }
        calls.push(bytes[..n].to_vec());
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// The start and the number of bytes
    Write(usize, usize),
    /// Stands for a `Write` of the rest of a block
    Fill,
    Flush,
    /// Calls `count_marks` for the stream with the pool
    Count,
    Nothing,
}
impl Step {
    fn run(self, stream: &mut BlockCompressedOutputStream, data: &[u8]) -> io::Result<()> {
        match self {
            Self::Write(start, length) => stream.write_all(&data[start..start + length]),
            Self::Flush => stream.flush(),
            Self::Fill | Self::Count | Self::Nothing => Ok(()),
        }
    }
}

/// The end of a stream
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Close,
    /// The program has an error of its own.
    Stop,
    Drop,
}

/// Cases that are too rare at random
#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    /// An index is written for blocks of the pool, and nothing fails.
    Indexed,
    /// The stream is dropped while the pool compresses blocks.
    Dropped,
    /// The write of the last block fails, no byte follows it, and the program stops for a reason
    /// of its own.
    LastBlock,
    /// A write fails once while the pool has blocks behind it.
    Once,
}

/// A position in a stream that counts its blocks: its mark, its file pointer, and the number of
/// the block with it
type Place = (i64, i64, u64);

/// Without a file name a stream compresses on the calling thread. Returns the number of blocks,
/// and whether the destination has failed.
fn compare_streams(
    random: &mut Random,
    data: &[u8],
    file: &Path,
    forced: Option<Case>,
) -> (u64, bool) {
    let mut steps = Vec::new();
    for _ in 0..random.pick(&[2, 20, 50]) {
        steps.push(match random.below(12) {
            0..=3 => {
                let length = match random.below(8) {
                    0 => random.pick(&[0, 1, C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE]),
                    1 => random.below(data.len()),
                    _ => random.below(6000),
                };
                Step::Write(random.below(data.len() - length + 1), length)
            }
            4 => Step::Fill,
            5..=8 => Step::Flush,
            9 if random.one_in(2) => Step::Count,
            _ => Step::Nothing,
        });
    }
    match random.below(4) {
        _ if forced.is_some() => {
            // Small blocks until the pool takes over
            steps.clear();
            for length in 1..12 {
                steps.extend([Step::Write(0, 100 * length), Step::Flush]);
            }
            steps.push(Step::Write(0, data.len()));
            match forced {
                Some(Case::LastBlock) => steps.push(Step::Fill),
                Some(Case::Once) if random.one_in(2) => steps.push(Step::Flush),
                _ => (),
            }
        }
        0 => steps.push(Step::Fill),
        // Several blocks for which nobody has waited
        1 => steps.push(Step::Write(0, data.len())),
        _ => (),
    }
    // Without a failure, for the numbers of the blocks and the size
    let level = match forced {
        Some(Case::Dropped | Case::Once) => 9,
        Some(_) => 1,
        None => random.below(10) as i32,
    };
    let calls = Calls::default();
    let sink = Sink::unlimited(&calls);
    let mut stream = BlockCompressedOutputStream::withCompressionLevel(sink, None, level).unwrap();
    let mut numbers = Vec::new();
    for step in &mut steps {
        if *step == Step::Fill {
            // Both streams get the same bytes, also after a failure that is still to be reported.
            let filled = (stream.mark() & 0xffff) as usize;
            *step = Step::Write(filled, C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE - filled);
        }
        step.run(&mut stream, data).unwrap();
        numbers.push(stream.block_number());
    }
    let blocks = stream.block_number();
    drop(stream);
    let size = calls.borrow().iter().map(Vec::len).sum::<usize>();
    let limit = match random.below(4) {
        // In the last block
        _ if forced == Some(Case::LastBlock) => size - 1 - random.below(30),
        _ if forced == Some(Case::Once) => size / 2 + random.below(size / 4),
        _ if forced.is_some() => usize::MAX,
        1 if size > 0 => size - 1 - random.below(size.min(30)),
        0 if size > 0 => random.below(size),
        _ => usize::MAX,
    };
    let once = forced == Some(Case::Once) || random.one_in(2);
    let piece = random.pick(&[usize::MAX, usize::MAX, usize::MAX, 700]);
    let end = match forced {
        Some(Case::Indexed) => End::Close,
        Some(Case::Dropped) => End::Drop,
        Some(Case::LastBlock) => End::Stop,
        _ => random.pick(&[End::Close, End::Stop, End::Drop]),
    };
    let what = format!("level {level}, limit {limit} of {size}, piece {piece}, {end:?}, {steps:?}");

    let indexed = forced == Some(Case::Indexed) || random.one_in(2);
    let calls: [[Calls; 2]; 2] = Default::default();
    let mut streams = [0, 1].map(|i| {
        let sink = Sink {
            piece,
            limit,
            once,
            ..Sink::unlimited(&calls[i][0])
        };
        let file = (i == 1).then_some(file);
        let stream = BlockCompressedOutputStream::withCompressionLevel(sink, file, level);
        let mut stream = stream.unwrap();
        if indexed {
            stream.addIndexer(Sink::unlimited(&calls[i][1])).unwrap();
        }
        stream
    });
    let mut errors: [Option<String>; 2] = [None, None];
    // Marks since the last call of `count_marks`, and pointers from before it
    let (mut places, mut old): (Vec<Place>, Vec<i64>) = Default::default();
    let mut counted = false;
    let check = |stream: &BlockCompressedOutputStream, places: &[Place], old: &[i64]| {
        for (mark, pointer, _) in places {
            assert_eq!(stream.resolve(*mark), *pointer, "{what}");
        }
        for pointer in old.iter().chain(&[-1]) {
            assert_eq!(stream.resolve(*pointer), *pointer, "{what}");
        }
    };
    for (i, step) in steps.iter().enumerate() {
        for (stream, error) in streams.iter_mut().zip(&mut errors) {
            if error.is_none() {
                *error = step.run(stream, data).err().map(|e| e.to_string());
            }
        }
        // The pool notices a failure at the same time or later.
        assert!(errors[1].is_none() || errors[0].is_some(), "{what}");
        let [plain, pooled] = &mut streams;
        if pooled.failed_block().is_none() {
            assert_eq!(pooled.block_number(), numbers[i], "step {i}, {what}");
        }
        if errors[0].is_some() {
            continue;
        }
        if *step == Step::Count {
            check(pooled, &places, &old);
            old.extend(places.drain(..).map(|place| place.1));
            pooled.count_marks();
            counted = true;
        }
        let pointer = plain.getFilePointer();
        if i % 7 == 6 && limit == usize::MAX {
            assert_eq!(pooled.getFilePointer(), pointer, "step {i}, {what}");
        }
        if let (true, Some((mark, start, number))) = (counted, places.first()) {
            // The blocks that have begun behind the mark
            let first = number + u64::from(start & 0xffff != 0);
            let last = numbers[i] + u64::from(pointer & 0xffff != 0);
            assert_eq!(pooled.blocks_begun(*mark), first..last, "step {i}, {what}");
        }
        if limit == usize::MAX {
            places.push((pooled.mark(), pointer, numbers[i]));
        }
        if let [.., a, b] = &places[..] {
            assert_eq!(a.0.cmp(&b.0), a.1.cmp(&b.1), "step {i}, {what}");
            let near =
                [(a.0, b.0), (a.1, b.1)].map(|(a, b)| Pointer::areInSameOrAdjacentBlocks(a, b));
            assert_eq!(near[0], near[1], "step {i}, {what}");
            assert_eq!(a.0 >> 16 == b.0 >> 16, a.1 >> 16 == b.1 >> 16, "{what}");
        }
    }
    // To resolve a mark is to wait for its block.
    if limit == usize::MAX && forced != Some(Case::Dropped) {
        check(&streams[1], &places, &old);
    }
    for (stream, error) in streams.iter_mut().zip(&mut errors) {
        if error.is_none() {
            let result = match end {
                End::Close => stream.close(),
                End::Stop => stream.settle(),
                End::Drop => Ok(()),
            };
            *error = result.err().map(|e| e.to_string());
        }
    }
    drop(streams);
    if end != End::Drop {
        assert_eq!(errors[0], errors[1], "{what}");
    }
    let [plain, pooled] = &calls;
    assert!(plain[0] == pooled[0], "{what}");
    assert!(plain[1] == pooled[1], "the index, {what}");
    // Both could be wrong in the same way.
    if limit == usize::MAX {
        let written = steps.iter().filter_map(|step| match step {
            Step::Write(start, length) => Some(&data[*start..start + length]),
            _ => None,
        });
        let written = written.collect::<Vec<_>>().concat();
        let mut read = Vec::new();
        let file = plain[0].borrow().concat();
        let result = MultiGzDecoder::new(&file[..]).read_to_end(&mut read);
        assert!(result.is_ok() || file.is_empty(), "{result:?}, {what}");
        // Only `close` writes the last block.
        let lost = written.len() - read.len();
        let most = C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE;
        assert!(
            lost == 0 || end != End::Close && lost <= most,
            "{lost}, {what}"
        );
        assert!(written.starts_with(&read), "{what}");
    }
    (blocks, errors[0].is_some())
}

/// Pieces of all kinds between equal bytes and random ones
fn mixed_data(random: &mut Random) -> Vec<u8> {
    let mut data = Vec::new();
    while data.len() < 300_000 {
        let values = random.pick(&[1, 4, 60, 256]);
        for _ in 0..random.below(20_000) {
            data.push(random.below(values) as u8);
        }
    }
    data
}

#[test]
fn a_stream_with_the_pool_writes_like_one_without() {
    let mut random = Random::new(5);
    let data = mixed_data(&mut random);
    let name = format!("pool-{}", std::process::id());
    let file = std::env::temp_dir().join(name);
    std::fs::write(&file, C::EMPTY_GZIP_BLOCK).unwrap();
    let (mut pooled, mut failed) = (0, 0);
    for i in 0..rounds(24) {
        let forced = match i % 8 {
            2..=4 => Some(Case::Once),
            5 => Some(Case::Indexed),
            6 => Some(Case::Dropped),
            7 => Some(Case::LastBlock),
            _ => None,
        };
        let (blocks, failure) = compare_streams(&mut random, &data, &file, forced);
        // The first eight blocks are compressed on the calling thread.
        pooled += usize::from(blocks > 12);
        failed += usize::from(failure);
    }
    std::fs::remove_file(file).unwrap();
    assert!(pooled > 8 && failed > 5, "{pooled} {failed}");
}

/// What a file without damage holds, where the bytes of its members start, and where a reader
/// finds an empty member or the end of the file
#[derive(Default)]
struct Content {
    bytes: Vec<u8>,
    starts: BTreeMap<i64, usize>,
    ends: HashSet<usize>,
}
impl Content {
    fn place(&self, pointer: i64) -> Option<usize> {
        Some(self.starts.get(&(pointer >> 16))? + (pointer & 0xffff) as usize)
    }
}

/// Members of a BGZF file, some of them empty or damaged
fn damaged_file(random: &mut Random, data: &[u8]) -> (Vec<u8>, Option<Content>) {
    let mut file = Vec::new();
    let mut content = Content::default();
    let damage = random.pick(&[0, 0, 30, 6]);
    // Members that state too large a size do not end the reading.
    let only_sizes = random.one_in(3);
    for _ in 0..random.below(60) {
        let mut member = Vec::new();
        let most = random.pick(&[10, 3000, C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE]);
        let start = random.below(data.len() - most);
        let part = &data[start..start + random.below(most)];
        let level = random.below(10) as i32;
        let stream = BlockCompressedOutputStream::withCompressionLevel(&mut member, None, level);
        let mut stream = stream.unwrap();
        stream.write_all(part).unwrap();
        stream.close().unwrap();
        drop(stream);
        content
            .starts
            .insert(file.len() as i64, content.bytes.len());
        content.bytes.extend(part);
        if random.one_in(12) {
            content.ends.insert(content.bytes.len());
        } else {
            member.truncate(member.len() - C::EMPTY_GZIP_BLOCK.len());
        }
        if damage > 0 && !member.is_empty() && random.one_in(damage) {
            let end = member.len();
            match if only_sizes { 3 } else { random.below(5) } {
                0 => member[random.below(end)] ^= 1 << random.below(8),
                // The header, the checksum or the size
                1 => member[random.below(18)] ^= 1 << random.below(8),
                2 => member[end - 8 + random.below(4)] ^= 1,
                3 => {
                    let size = random.below(1 << 16) as u32;
                    member[end - 4..].copy_from_slice(&size.to_le_bytes());
                }
                _ => member.truncate(random.below(end)),
            }
        }
        file.extend(member);
    }
    if random.one_in(2) {
        file.extend(C::EMPTY_GZIP_BLOCK);
    }
    content.ends.insert(content.bytes.len());
    (file, (damage == 0).then_some(content))
}

/// Whether no member from this address on states more than 1 MiB. A reader makes room for the
/// size that the end of a member states before it looks at anything else.
fn sizes_are_small(file: &[u8], mut address: usize) -> bool {
    let number = |at: usize, bytes: usize| {
        let part = file.get(at..at + bytes)?;
        Some(part.iter().rev().fold(0, |n, &b| n << 8 | usize::from(b)))
    };
    while let Some(length) = number(address + C::BLOCK_LENGTH_OFFSET, 2) {
        address += length + 1;
        if number(address.saturating_sub(4), 4).is_some_and(|size| size > 1 << 20) {
            return false;
        }
    }
    true
}

/// The same calls of two streams, of which one may inflate members before they are needed
#[test]
fn a_stream_that_reads_ahead_answers_like_one_that_does_not() {
    let mut random = Random::new(6);
    let data = mixed_data(&mut random);
    let (mut read, mut failed, mut sought, mut checked) = (0, 0, 0, 0);
    for _ in 0..rounds(25) {
        let (file, mut content) = damaged_file(&mut random, &data);
        if !sizes_are_small(&file, 0) {
            continue;
        }
        let open = || BlockCompressedInputStream::fromSeekable(ByteArraySeekableStream::new(&file));
        let (mut plain, mut ahead) = (open(), open());
        let mut places = vec![0];
        let mut calls = Vec::new();
        // The next byte. The plain stream has a cursor like the other one, so what it reads is
        // compared with the content too.
        let mut at = Some(0);
        for _ in 0..random.below(120) {
            if random.one_in(if calls.is_empty() { 1 } else { 8 }) {
                ahead.start_inflate();
            }
            let show = |e: io::Error| (e.kind(), e.to_string());
            let results = match random.below(10) {
                0 => {
                    calls.push("available".to_owned());
                    [&plain, &ahead].map(|stream| {
                        let count = stream.available();
                        (count.map(i64::from).map_err(show), 0)
                    })
                }
                1 | 2 => {
                    // Now and then to where the stream is: two seeks in the same member
                    let back = random.pick(&[1, places.len().min(20)]);
                    let place = places[places.len() - 1 - random.below(back)];
                    // Within the member, or behind its end
                    let place = place + random.pick(&[0, 0, 0, 1, 100, 70_000]);
                    if !sizes_are_small(&file, (place >> 16) as usize) {
                        continue;
                    }
                    calls.push(format!("seek {} {}", place >> 16, place & 0xffff));
                    sought += 1;
                    let results = [&mut plain, &mut ahead]
                        .map(|stream| (stream.seek(place).map(|()| 0).map_err(show), 0));
                    if results[0].0.is_err() {
                        // As in HTSJDK, the block from before can stay without the file going
                        // back to it. The next seek then finds it, but not the one after it.
                        content = None;
                    }
                    at = content.as_ref().and_then(|content| content.place(place));
                    results
                }
                _ => {
                    let most = random.pick(&[0, 1, 500, 5000, 70_000]);
                    calls.push(format!("read {most}"));
                    let mut read_to = None;
                    let results = [&mut plain, &mut ahead].map(|stream| {
                        let mut bytes = vec![0; most];
                        let result = stream.readBuffer(&mut bytes);
                        if let (Some(content), Some(at)) = (&content, at) {
                            // -1 at an end
                            let n = result.as_ref().map_err(|e| format!("{e}: {calls:?}"));
                            let n = *n.unwrap();
                            let end = at + n.max(0) as usize;
                            assert!(content.bytes[at..end] == bytes[..end - at], "{calls:?}");
                            assert!(end - at == most || content.ends.contains(&end), "{calls:?}");
                            read_to = Some(end);
                            checked += 1;
                        }
                        (result.map(i64::from).map_err(show), crc32fast::hash(&bytes))
                    });
                    at = read_to;
                    results
                }
            };
            let what = || format!("{calls:?}, {} bytes", file.len());
            assert_eq!(results[0], results[1], "{}", what());
            // It refuses a position behind 65,535 bytes of a member that states too large a size.
            let position = |stream: &BlockCompressedInputStream| {
                catch_unwind(AssertUnwindSafe(|| stream.getFilePointer())).ok()
            };
            let place = position(&plain);
            assert_eq!(place, position(&ahead), "{}", what());
            match &results[0].0 {
                Ok(_) => read += 1,
                Err(_) => failed += 1,
            }
            places.extend(place);
        }
    }
    assert!(
        read > 500 && failed > 30 && sought > 100 && checked > 200,
        "{read} {failed} {sought} {checked}"
    );
}

/// Two writers can have one file. A program then settles the writer after each record, so that
/// the blocks come in the order of the records.
#[test]
fn a_settled_vcf_writer_has_written_all_full_blocks() {
    let name = format!("settled-{}.vcf.gz", std::process::id());
    let path = std::env::temp_dir().join(name);
    let length = |bytes: &[u8]| {
        let mut stream = BlockCompressedInputStream::new(bytes);
        io::copy(&mut stream, &mut io::sink()).unwrap() as usize
    };
    let mut random = Random::new(17);
    let mut records = |writer: &mut dyn VariantContextWriter| {
        let header = VCFHeader::new();
        writer.writeHeader(&header).unwrap();
        for i in 1..30_000 {
            let alleles = [Allele::create("A", true), Allele::createAlternate("C")];
            let mut record = VariantContextBuilder::new();
            let id = format!("{:x}{:x}", random.next(), random.next());
            record.chr("c").start(i).stop(i).id(&*id);
            record.alleles(alleles.map(Result::unwrap));
            writer.add(record.make().unwrap()).unwrap();
        }
        writer.settle().unwrap();
        let settled = std::fs::read(&path).unwrap();
        writer.close().unwrap();
        (length(&settled), length(&std::fs::read(&path).unwrap()))
    };
    for asynchronous in [false, true] {
        let mut builder = VariantContextWriterBuilder::new();
        builder
            .clearOptions()
            .modifyOption(Options::USE_ASYNC_IO, asynchronous)
            .unsetBuffering()
            .setOutputPath(&path)
            .unwrap();
        let block = C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE;
        let (settled, all) = records(&mut builder.build().unwrap());
        assert!(all > 20 * block);
        assert_eq!(settled, all / block * block);
        let mut sorting =
            SortingVariantContextWriter::withOwnership(builder.build().unwrap(), 0, true);
        let (settled, all) = records(&mut sorting);
        assert!(settled > all - 2 * block);
    }
    std::fs::remove_file(&path).unwrap();
}
