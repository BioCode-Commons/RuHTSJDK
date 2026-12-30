//! The index of a BAM file, read through a window: EQH-INDEX-WINDOW.
use crate::htsjdk::samtools::{
    AbstractBAMFileIndex, BAMFileSpan, BAMIndexError, CSIIndex, Chunk, DiskBasedBAMFileIndex,
    IndexFileBuffer, MemoryMappedFileBuffer, SAMSequenceDictionary, SAMSequenceRecord,
};
use crate::testing::{rounds, Random};
use std::io::{self, ErrorKind};

/// A file that is read for each value
struct Plain {
    bytes: Vec<u8>,
    position: usize,
    open: bool,
    reads_left: usize,
}
impl Plain {
    fn new(bytes: &[u8]) -> Self {
        Self {
            bytes: bytes.to_vec(),
            position: 0,
            open: true,
            reads_left: usize::MAX,
        }
    }
    fn check(&self) -> io::Result<()> {
        match self.open {
            true => Ok(()),
            false => Err(io::Error::new(ErrorKind::BrokenPipe, "Stream closed")),
        }
    }
}
impl IndexFileBuffer for Plain {
    fn readBytes(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        self.check()?;
        assert!(self.reads_left > 0, "repeated bin reads");
        self.reads_left -= 1;
        let Some(found) = self.bytes.get(self.position..self.position + bytes.len()) else {
            let text = "BufferUnderflowException";
            return Err(io::Error::new(ErrorKind::UnexpectedEof, text));
        };
        bytes.copy_from_slice(found);
        self.position += bytes.len();
        Ok(())
    }
    fn skipBytes(&mut self, count: i32) -> io::Result<()> {
        self.seek(i64::from((self.position as i32).wrapping_add(count)))
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        let invalid = |text: String| Err(io::Error::new(ErrorKind::InvalidInput, text));
        let length = self.bytes.len();
        if i32::try_from(position).is_err() {
            return invalid("integer overflow".to_owned());
        }
        self.check()?;
        match usize::try_from(position) {
            Err(_) => invalid(format!("newPosition < 0: ({position} < 0)")),
            Ok(position) if position > length => {
                invalid(format!("newPosition > limit: ({position} > {length})"))
            }
            Ok(position) => {
                self.position = position;
                Ok(())
            }
        }
    }
    fn position(&self) -> io::Result<i64> {
        self.check()?;
        Ok(self.position as i64)
    }
    fn close(&mut self) -> io::Result<()> {
        self.open = false;
        Ok(())
    }
}

fn text<T: std::fmt::Debug>(result: io::Result<T>) -> Result<T, String> {
    result.map_err(|error| format!("{:?}: {error}", error.kind()))
}

#[test]
fn a_window_is_the_file() {
    const WINDOW: usize = 1 << 16;
    let path = std::env::temp_dir().join(format!("window-{}", std::process::id()));
    let mut random = Random::new(1);
    let (mut across, mut failed) = (0, 0);
    for round in 0..rounds(40) {
        let length = random.pick(&[0, 3, 9, WINDOW - 1, WINDOW, WINDOW + 1, 200_000]);
        let mut bytes: Vec<u8> = Vec::with_capacity(length + 8);
        while bytes.len() < length {
            bytes.extend(random.next().to_le_bytes());
        }
        bytes.truncate(length);
        std::fs::write(&path, &bytes).unwrap();
        let mut found = MemoryMappedFileBuffer::new(&path).unwrap();
        let mut plain = Plain::new(&bytes);
        for step in 0..200 {
            let what = format!("round {round}, step {step}, {length} bytes");
            let start = plain.position;
            let near = |random: &mut Random| {
                let places = [0, start, start + WINDOW, length, length / 2];
                (random.pick(&places) + random.below(20)) as i64 - 10
            };
            match random.below(100) {
                0..40 => {
                    let found = [
                        text(found.readInteger()),
                        text(found.position().map(|n| n as i32)),
                    ];
                    let plain = [
                        text(plain.readInteger()),
                        text(plain.position().map(|n| n as i32)),
                    ];
                    assert_eq!(found, plain, "{what}");
                    failed += usize::from(found[0].is_err());
                }
                40..60 => assert_eq!(text(found.readLong()), text(plain.readLong()), "{what}"),
                60..75 => {
                    let sizes = [0, 1, 16, 40_000, WINDOW - 1, WINDOW, WINDOW + 1, 70_000];
                    let n = random.pick(&sizes);
                    let [mut a, mut b] = [vec![0; n], vec![0; n]];
                    let result = text(found.readBytes(&mut a));
                    assert_eq!(result, text(plain.readBytes(&mut b)), "{what}");
                    assert!(result.is_err() || a == b, "{what}");
                    across += usize::from(result.is_ok() && n > 1000);
                }
                75..85 => {
                    let count = random.pick(&[-8, 16, 0, 5, 65_530, i32::MAX, i32::MIN]);
                    assert_eq!(
                        text(found.skipBytes(count)),
                        text(plain.skipBytes(count)),
                        "{what}"
                    );
                }
                85..99 => {
                    let place = match random.one_in(20) {
                        true => random.pick(&[i64::MAX, i64::from(i32::MAX) + 1, -1]),
                        false => near(&mut random),
                    };
                    assert_eq!(text(found.seek(place)), text(plain.seek(place)), "{what}");
                }
                _ if random.one_in(4) => {
                    assert_eq!(text(found.close()), text(plain.close()), "{what}");
                }
                _ => (),
            }
            assert_eq!(text(found.position()), text(plain.position()), "{what}");
        }
    }
    std::fs::remove_file(path).unwrap();
    assert!(across > 40 && failed > 100);
}

const LENGTHS: [i32; 3] = [40_000_000, 100_000, 600_000_000];

/// An index with some bins of each level. Its numbers can be wrong.
fn index(random: &mut Random, wrong: usize) -> Vec<u8> {
    let references = random.pick(&[1, 2, 3, 3]);
    let mut file = b"BAI\x01".to_vec();
    let int = |file: &mut Vec<u8>, value: i32| file.extend(value.to_le_bytes());
    int(&mut file, references);
    for length in &LENGTHS[..references as usize] {
        // Few places, so that the regions below find some of the bins, and some come twice
        let last = (length >> 14).min(32_767);
        let bins: Vec<_> = random.many(30, |random| {
            let window = random.pick(&[0, 1, 5, 6, 7, 8, last / 2, last - 1, last]);
            let level = random.pick(&[
                (0, 15),
                (1, 12),
                (9, 9),
                (73, 6),
                (585, 3),
                (4681, 0),
                (4681, 0),
            ]);
            match random.below(60) {
                0 => 37_450,
                1 if wrong > 0 => random.pick(&[-1, 37_449, 37_451, 4681 + last + 1, i32::MAX]),
                _ => level.0 + (window >> level.1),
            }
        });
        int(&mut file, bins.len() as i32);
        for bin in bins {
            let count = match random.below(100) {
                0 if wrong > 0 => random.pick(&[-1, 1000, i32::MIN]),
                _ if bin == 37_450 => 2,
                1..4 => 700,
                _ => random.below(4) as i32,
            };
            int(&mut file, count);
            let place = file.len() - 4;
            file.splice(place..place, bin.to_le_bytes());
            for _ in 0..count.clamp(0, 700) {
                let start = (random.below(1 << 20) as i64) << 16 | random.below(500) as i64;
                file.extend(start.to_le_bytes());
                file.extend((start + (random.below(1 << 18) as i64)).to_le_bytes());
            }
        }
        let windows = random.pick(&[0, 1, 6, 7, 9, 300, last + 1]);
        int(&mut file, windows);
        let mut offset = 0;
        for _ in 0..windows {
            offset += (random.below(3) as i64) << 28;
            file.extend(offset.to_le_bytes());
        }
    }
    if random.one_in(2) {
        file.extend(7_i64.to_le_bytes());
    }
    for _ in 0..wrong / 2 {
        let at = random.below(file.len());
        file[at] = random.pick(&[0, 1, 0xff, 0x80]);
    }
    if wrong == 1 {
        file.truncate(random.below(file.len()));
    }
    file
}

#[test]
fn bins_outside_the_region_can_be_left_out() {
    let path = std::env::temp_dir().join(format!("index-{}.bai", std::process::id()));
    let mut random = Random::new(1);
    let (mut spans, mut empty, mut failed, mut none) = (0, 0, 0, 0);
    let show = |span: Result<Option<BAMFileSpan>, BAMIndexError>| {
        span.map(|span| span.map(|span| span.getChunks().to_vec()))
            .map_err(|error| error.to_string())
    };
    for round in 0..rounds(150) {
        let wrong = random.pick(&[0, 0, 0, 1, 2, 4]);
        let bytes = index(&mut random, wrong);
        std::fs::write(&path, &bytes).unwrap();
        let mut dictionary = SAMSequenceDictionary::new();
        for (i, &length) in LENGTHS.iter().enumerate() {
            let record = SAMSequenceRecord::new(&format!("c{i}"), length).unwrap();
            dictionary.addSequence(record).unwrap();
        }
        let dictionary = (!random.one_in(3)).then_some(&dictionary);
        let found = DiskBasedBAMFileIndex::new(&path, dictionary);
        let name = path.file_name().unwrap().to_str();
        let plain =
            AbstractBAMFileIndex::fromBuffer(Box::new(Plain::new(&bytes)), name, dictionary);
        let (mut found, mut plain) = match (found, plain) {
            (Ok(found), Ok(plain)) => (found, plain),
            (found, plain) => {
                let errors = [found.err(), plain.err()].map(|e| e.map(|e| e.to_string()));
                assert_eq!(errors[0], errors[1], "round {round}");
                continue;
            }
        };
        for _ in 0..12 {
            let reference = random.pick(&[0, 0, 1, 1, 2, 3, -1]);
            let place = |random: &mut Random| {
                let window = random.pick(&[0, 1, 5, 6, 7, 8, 1220, 2441, 32_767]);
                (window << 14) + random.pick(&[-1, 0, 1, 2, 9000])
            };
            let (start, end) = match random.below(8) {
                0 => (0, 0),
                1 => (place(&mut random), place(&mut random)),
                2 => (place(&mut random), 0),
                _ => {
                    let start = place(&mut random);
                    (start, start + random.pick(&[0, 1, 100, 16_384, 200_000]))
                }
            };
            // Every bin is made, as in HTSJDK.
            let mut expected = || {
                let Some(content) = plain.query(reference, start, end)? else {
                    return Ok(None);
                };
                let least = content.getLinearIndex().getMinimumOffset(start);
                let least = least.map_err(BAMIndexError::Index)?;
                let mut chunks = content.getAllChunks();
                let chunks = Chunk::optimizeChunkList(&mut chunks, least)?;
                Ok(Some(BAMFileSpan::fromChunks(chunks)))
            };
            let expected = show(expected());
            let found = show(found.getSpanOverlapping(reference, start, end));
            assert_eq!(found, expected, "round {round}: {reference}:{start}-{end}");
            match found {
                Ok(Some(chunks)) if chunks.is_empty() => empty += 1,
                Ok(Some(_)) => spans += 1,
                Ok(None) => none += 1,
                Err(_) => failed += 1,
            }
        }
    }
    std::fs::remove_file(path).unwrap();
    assert!(spans > 300 && empty > 50 && failed > 200 && none > 50);
}

/// An index of one reference with two bins, and the places of its counts: the bins, the chunks of the
/// first one and those of the metadata.
fn small(csi: bool) -> (Vec<u8>, [usize; 3]) {
    let mut file = Vec::new();
    match csi {
        true => {
            file.extend(b"CSI\x01");
            file.extend([14, 5, 0, 1].map(i32::to_le_bytes).concat());
        }
        false => {
            file.extend(b"BAI\x01");
            file.extend(1_i32.to_le_bytes());
        }
    }
    let mut places = [file.len(), 0, 0];
    file.extend(2_i32.to_le_bytes());
    for (i, (bin, chunks)) in [(4681_i32, 1_i64), (37_450, 2)].into_iter().enumerate() {
        file.extend(bin.to_le_bytes());
        if csi {
            file.extend(77_i64.to_le_bytes());
        }
        places[i + 1] = file.len();
        file.extend((chunks as i32).to_le_bytes());
        for value in 0..2 * chunks {
            file.extend((100 * value + bin as i64).to_le_bytes());
        }
    }
    if !csi {
        file.extend([1, 0, 0].map(i32::to_le_bytes).concat());
    }
    (file, places)
}

/// HTSJDK multiplies the counts as `int`, and a negative one ends a loop at once.
#[test]
fn a_damaged_count_can_have_the_effect_of_the_right_one() {
    for csi in [false, true] {
        let (file, [bins, chunks, meta]) = small(csi);
        let read = |place: usize, bit: u32| {
            let mut file = file.clone();
            let count: [u8; 4] = file[place..place + 4].try_into().unwrap();
            let count = u32::from_le_bytes(count) ^ 1_u32.checked_shl(bit).unwrap_or(0);
            file[place..place + 4].copy_from_slice(&count.to_le_bytes());
            let buffer = Box::new(Plain::new(&file));
            let found = match csi {
                true => CSIIndex::fromBuffer(buffer, None, None)
                    .and_then(|mut index| index.getMetaData(0)),
                false => AbstractBAMFileIndex::fromBuffer(buffer, None, None)
                    .and_then(|mut index| index.getMetaData(0)),
            };
            found
                .map(Option::unwrap)
                .map(|found| (found.getFirstOffset(), found.getAlignedRecordCount()))
                .map_err(|error| error.to_string())
        };
        let right = Ok((37_450, 37_650));
        assert_eq!(read(chunks, u32::MAX), right);
        for bit in 28..32 {
            assert_eq!(read(chunks, bit), right, "{csi}: {bit}");
        }
        let error = read(chunks, 27).unwrap_err();
        assert!(error.starts_with("newPosition < 0: (-21474"), "{error}");
        assert_ne!(read(chunks, 1), right);
        assert!(read(bins, 3).is_err());
        // No bin is read, or no chunk of the metadata.
        assert_eq!(read(bins, 31), Ok((-1, 0)));
        assert_eq!(read(meta, 31), Ok((-1, 0)));
    }
}

#[test]
fn a_backward_skip_can_repeat_the_same_bins() {
    // The two bins take us back to the first. The next linear count depends on parity.
    for (count, end) in [(1_000_000, 40), (1_000_001, 56)] {
        let mut bytes = b"BAI\x01".to_vec();
        bytes.extend([2, count, 3, 0, 4, -1].map(i32::to_le_bytes).concat());
        let mut plain = Plain::new(&bytes);
        plain.reads_left = 20;
        let mut index = AbstractBAMFileIndex::fromBuffer(Box::new(plain), None, None).unwrap();
        let error = index.query(1, 1, 1).err().unwrap();
        assert_eq!(
            error.to_string(),
            format!("newPosition > limit: ({end} > 28)")
        );
    }
}
