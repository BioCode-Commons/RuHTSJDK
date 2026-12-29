//! A tabix index that ends too early or states wrong lengths.
use crate::htsjdk::{
    samtools::{
        seekablestream::ByteArraySeekableStream,
        util::{input_warnings, BlockCompressedInputStream, BlockCompressedOutputStream},
    },
    tribble::{
        index::{Index, IndexFactory},
        readers::{TabixIteratorLineReader, TabixReader},
    },
    variant::vcf::VCFCodec,
};
use crate::throwable::throwable;
use std::{
    fs,
    io::{Read, Write},
};

fn compress(bytes: &[u8]) -> Vec<u8> {
    let mut packed = Vec::new();
    let mut out = BlockCompressedOutputStream::new(&mut packed, None).unwrap();
    out.write_all(bytes).unwrap();
    out.close().unwrap();
    drop(out);
    packed
}

/// The numbers of lines that queries of both contigs find, or the class of the exception.
fn lines(vcf: &[u8], index: &[u8]) -> Result<[usize; 2], &'static str> {
    let stream = |bytes: &[u8]| ByteArraySeekableStream::new(bytes.to_vec());
    let reader = TabixReader::fromStreams("x", stream(vcf), stream(&compress(index)));
    let mut reader = reader.map_err(|e| throwable(&e).map_or("io", |e| e.className()))?;
    Ok(["1", "2"].map(|name| {
        let mut query = reader.queryChromosome(name, 0, 70_000);
        std::iter::from_fn(|| query.nextLine().unwrap()).count()
    }))
}

#[test]
fn missing_bytes_of_an_index_are_zeros() {
    let mut text = String::from(
        "##fileformat=VCFv4.2\n##contig=<ID=1>\n##contig=<ID=2>\n\
        #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\n",
    );
    for name in ["1", "2"] {
        for pos in [1, 20_000, 40_000, 60_000] {
            text += &format!("{name}\t{pos}\t.\tA\tC\t.\t.\t.\n");
        }
    }
    let vcf = compress(text.as_bytes());
    let path = std::env::temp_dir().join(format!("tabix-cut-{}.vcf.gz", std::process::id()));
    fs::write(&path, &vcf).unwrap();
    let index = IndexFactory::createTabixIndex(&path, &mut VCFCodec::new(), None).unwrap();
    index.writeBasedOnFeaturePath(&path).unwrap();
    let tbi = path.with_extension("gz.tbi");
    let mut bytes = Vec::new();
    BlockCompressedInputStream::fromFile(&tbi)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    fs::remove_file(tbi).unwrap();
    fs::remove_file(path).unwrap();

    assert_eq!(lines(&vcf, &bytes), Ok([4, 4]));
    // Without its last entries the index loses lines, but a reader can use it. Each byte that
    // the block of names lacks is one more name, though.
    for cut in 0..bytes.len() {
        let found = lines(&vcf, &bytes[..cut]);
        if (33..39).contains(&cut) {
            assert_eq!(found, Err("java.lang.ArrayIndexOutOfBoundsException"));
        } else {
            let found = found.unwrap();
            assert!(found.iter().all(|&n| n <= 4), "{cut}: {found:?}");
        }
    }
    let names = 36 + 4;
    assert_eq!(lines(&vcf, &bytes[..names]), Ok([0, 0]));
    // Only a query can miss records. Reading the index alone is no reason to warn.
    let stream = |bytes: &[u8]| ByteArraySeekableStream::new(bytes.to_vec());
    let index = stream(&compress(&bytes[..names]));
    let mut reader = TabixReader::fromNamedStreams("x", stream(&vcf), "cut.tbi", index).unwrap();
    assert!(!input_warnings::has_warned("cut.tbi"));
    reader.query(0, 0, 9);
    assert!(input_warnings::has_warned("cut.tbi"));
    let with = |at: usize, n: i32| {
        let mut bytes = bytes.clone();
        bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
        lines(&vcf, &bytes)
    };
    assert_eq!(with(4, -1), Err("java.lang.NegativeArraySizeException"));
    assert_eq!(with(4, 1), Err("java.lang.ArrayIndexOutOfBoundsException"));
    assert_eq!(with(names, -1), Err("java.lang.IllegalArgumentException"));
    assert_eq!(with(names + 8, i32::MAX), Err("java.lang.OutOfMemoryError"));
}

#[test]
fn substring_errors_survive_tabix_queries() {
    let mut index = b"TBI\x01".to_vec();
    // SAM preset, one reference and one chunk covering the record.
    for n in [1_i32, 1, 3, 4, 0, 64, 0, 5] {
        index.extend(n.to_le_bytes());
    }
    index.extend(b"chr1\0");
    for n in [1_i32, 0, 1] {
        index.extend(n.to_le_bytes());
    }
    index.extend(0_i64.to_le_bytes());
    index.extend(17_i64.to_le_bytes());
    index.extend(0_i32.to_le_bytes());
    let stream = |data: &[u8]| ByteArraySeekableStream::new(compress(data));
    let mut reader =
        TabixReader::fromStreams("x", stream(b"r\t0\tchr1\t1\t60\t1M\n"), stream(&index)).unwrap();
    for (region, expected) in [("chr1:１-２", [0, 0, 2]), ("chr1:٣-٤", [0, 2, 4])] {
        assert_eq!(reader.parseReg(region).unwrap(), expected);
        reader.queryRegion(region).unwrap();
    }
    assert!(reader.parseReg("chr1:２１４７４８３６４８").is_err());
    let check = |err: std::io::Error, message: &str| {
        let error = throwable(&err).unwrap();
        assert_eq!(
            error.className(),
            "java.lang.StringIndexOutOfBoundsException"
        );
        assert_eq!(error.getMessage().as_deref(), Some(message));
    };
    // The first hyphen precedes the colon. Java counts UTF-16 units.
    check(
        reader.parseReg("a😀-b:2").unwrap_err(),
        "begin 6, end 3, length 7",
    );
    // HTSJDK looks for a tab after the CIGAR even in the final column.
    let mut lines = TabixIteratorLineReader::new(reader.query(0, 0, 100));
    check(lines.readLine().unwrap_err(), "begin 14, end -1, length 16");
}
