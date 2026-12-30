//! A query for many loci: EQH-SPARSE-BAM.
use crate::htsjdk::samtools::{
    util::{parallelism, BlockCompressedInputStream, BlockCompressedStreamConstants},
    QueryInterval, SAMFileWriterFactory, SamInputResource, SamReader, SamReaderFactory,
    SamReaderFactoryOption,
};
use crate::testing::{rounds, Random};
use std::{fmt::Write, fs, io::Cursor, path::Path};

const LENGTH: i32 = 400_000;

/// Write reads in the order of their positions, with an index.
fn write(random: &mut Random, path: &Path) {
    let mut sam = format!("@HD\tVN:1.6\tSO:coordinate\n@SQ\tSN:c\tLN:{LENGTH}\n");
    let mut starts: Vec<_> = (0..3000)
        .map(|_| random.below(LENGTH as usize - 200))
        .collect();
    starts.sort_unstable();
    for (i, start) in starts.into_iter().enumerate() {
        let n = random.pick(&[50, 100, 150]);
        let mut letters = |of: &[u8]| (0..n).map(|_| random.pick(of) as char).collect::<String>();
        let (bases, qualities) = (letters(b"ACGT"), letters(b"#5:?FI"));
        writeln!(
            sam,
            "r{i}\t0\tc\t{}\t60\t{n}M\t*\t0\t0\t{bases}\t{qualities}",
            start + 1
        )
        .unwrap();
    }
    let input = SamInputResource::ofInputStream(Cursor::new(sam.into_bytes()));
    let mut reader = SamReaderFactory::makeDefault().openResource(input).unwrap();
    let header = reader.getSharedFileHeader().unwrap();
    let mut factory = SAMFileWriterFactory::new();
    factory.setCreateIndex(true);
    let mut writer = factory.makeBAMWriter(header, true, path).unwrap();
    for record in reader.iterator().unwrap() {
        writer.addAlignment(record.unwrap()).unwrap();
    }
    writer.close().unwrap();
}

/// Member boundaries, ending at the start of the empty BGZF terminator.
fn boundaries(bytes: &[u8]) -> Vec<usize> {
    let data = bytes
        .strip_suffix(&BlockCompressedStreamConstants::EMPTY_GZIP_BLOCK)
        .unwrap();
    let mut starts = vec![0];
    let mut at = 0;
    while at < data.len() {
        let size = u16::from_le_bytes([data[at + 16], data[at + 17]]);
        at += usize::from(size) + 1;
        starts.push(at);
    }
    assert_eq!(at, data.len());
    starts
}

/// The names of the records, and the error at the end.
fn names(path: &Path, loci: &[QueryInterval], sparse: bool) -> Vec<String> {
    let input = SamInputResource::ofPath(path);
    let mut factory = SamReaderFactory::makeDefault();
    factory.enable([SamReaderFactoryOption::CACHE_FILE_BASED_INDEXES]);
    let opened = match sparse {
        true => SamReaderFactory::open_for_loci(input, None),
        false => factory.openResource(input),
    };
    let mut reader = match opened {
        Ok(reader) => reader,
        Err(error) => return vec![error.to_string()],
    };
    let mut out = Vec::new();
    match reader.query(loci, false) {
        Err(error) => out.push(error.to_string()),
        Ok(records) => {
            for record in records {
                match record {
                    Ok(record) => out.push(record.tryGetReadName().unwrap().unwrap().to_owned()),
                    Err(error) => {
                        out.push(error.to_string());
                        break;
                    }
                }
            }
        }
    }
    out
}

#[test]
fn a_query_for_many_loci_is_the_ordinary_query() {
    if parallelism::threads() < 2 {
        return; // Then there is only the ordinary query.
    }
    let mut random = Random::new(11);
    let path = std::env::temp_dir().join(format!("sparse-{}.bam", std::process::id()));
    let mut complete = 0;
    for round in 0..rounds(2) {
        write(&mut random, &path);
        let good = fs::read(&path).unwrap();
        let starts = boundaries(&good);
        assert!(starts.len() > 6);
        for damage in 0..12 {
            let mut bytes = good.clone();
            let member = 1 + random.below(starts.len() - 2);
            let end = starts[member + 1];
            match damage {
                0..3 => (),
                3..7 => {
                    let size = random.pick(&[562_303_298, 65_537, 65_536, 100, i32::MAX, -1]);
                    bytes[end - 4..end].copy_from_slice(&i32::to_le_bytes(size));
                }
                7..11 => bytes[starts[member] + random.below(end - starts[member])] ^= 0x41,
                _ => bytes.truncate(end - random.below(200)),
            }
            fs::write(&path, &bytes).unwrap();
            let mut place = 1 + random.below(3000) as i32;
            let step = random.pick(&[300, 2000, 5000]);
            let mut loci = Vec::new();
            while place < LENGTH && loci.len() < 500 {
                loci.push(QueryInterval::new(0, place, place + random.below(3) as i32).unwrap());
                place += 5 + random.below(step) as i32;
            }
            let expected = names(&path, &loci, false);
            let found = names(&path, &loci, true);
            assert_eq!(
                found,
                expected,
                "round {round}, damage {damage}, {} loci",
                loci.len()
            );
            complete += usize::from(expected.len() > 100);
        }
    }
    assert!(complete > 5, "{complete}");
    fs::remove_file(path.with_extension("bai")).unwrap();
    fs::remove_file(path).unwrap();
}

/// A thread that reads ahead must not take memory that the reader behind it needs.
#[test]
fn a_member_with_a_wrong_size_can_be_refused() {
    let path = std::env::temp_dir().join(format!("sparse-size-{}.bam", std::process::id()));
    write(&mut Random::new(12), &path);
    let mut bytes = fs::read(&path).unwrap();
    let starts = boundaries(&bytes);
    bytes[starts[3] - 4..starts[3]].copy_from_slice(&i32::to_le_bytes(100_000));
    fs::write(&path, &bytes).unwrap();
    for (member, small) in [(1, true), (2, true), (2, false), (3, true)] {
        let mut stream = BlockCompressedInputStream::fromFile(&path).unwrap();
        if small {
            stream.refuse_large_members();
        }
        let result = stream.seek((starts[member] as i64) << 16);
        assert_eq!(result.is_err(), small && member == 2, "{member} {small}");
    }
    fs::remove_file(path.with_extension("bai")).unwrap();
    fs::remove_file(path).unwrap();
}
