//! Messages of readers, writers and codecs. The texts and their order are those of HTSJDK 5.0.0.
use crate::htsjdk::{
    samtools::{
        util::{
            held_messages::{hold, texts, Hold},
            BlockCompressedInputStream, BlockCompressedOutputStream,
            BlockCompressedStreamConstants, Log, StringLineReader,
        },
        BAMFileWriter, BamFileIoUtils, GroupOrder, SAMFileHeader, SAMFileWriter,
        SAMFileWriterFactory, SAMRecord, SAMSequenceDictionary, SAMSequenceRecord,
        SAMTextHeaderCodec, SBIIndex, SBIIndexHeader, SBIIndexMerger, SamInputResource, SamReader,
        SamReaderFactory, SortOrder, ValidationStringency,
    },
    tribble::{gff::Gff3Codec, AsciiFeatureCodec},
    variant::{
        variantcontext::writer::{VariantContextWriter, VariantContextWriterBuilder},
        vcf::VCFHeader,
    },
};
use crate::throwable::throwable;
use std::{
    io::{Read, Write},
    path::PathBuf,
};

/// Without the message about libdeflate, which comes once in a process.
fn lines(held: &Hold) -> Vec<String> {
    let mut lines = texts(&held.take());
    lines.retain(|line| !line.starts_with("DeflaterFactory\t"));
    lines
}

const EMPTY: [u8; 28] = BlockCompressedStreamConstants::EMPTY_GZIP_BLOCK;

struct Directory(PathBuf);
impl Directory {
    fn new(name: &str) -> Self {
        let name = format!("messages-{name}-{}", std::process::id());
        let path = std::env::temp_dir().canonicalize().unwrap().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn uri(&self, name: &str) -> String {
        format!("file://{}/{name}", self.0.display())
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_writer_names_an_unknown_extension() {
    let directory = Directory::new("extension");
    let held = hold();
    for (name, uri) in [
        ("a.sam", None),
        ("b.bam", None),
        ("c", Some("c")),
        ("d e.%dat", Some("d%20e.%25dat")),
        ("f.BAM", Some("f.BAM")),
    ] {
        let factory = SAMFileWriterFactory::new();
        let path = directory.0.join(name);
        let writer = factory.makeWriter(SAMFileHeader::new(), true, path, None);
        writer.unwrap().close().unwrap();
        let expected: Vec<_> = uri
            .map(|uri| {
                format!(
                    "SAMFileWriterFactory\tUnknown file extension, assuming BAM format when writing file: {}",
                    directory.uri(uri)
                )
            })
            .into_iter()
            .collect();
        assert_eq!(lines(&held), expected, "{name}");
    }
}

#[test]
fn a_cram_writer_without_a_reference_says_what_it_does() {
    let directory = Directory::new("cram");
    let held = hold();
    let factory = SAMFileWriterFactory::new();
    let path = directory.0.join("a.cram");
    let writer = factory.makeWriter(SAMFileHeader::new(), true, path, None);
    writer.unwrap().close().unwrap();
    let first = format!(
        "Reference fasta is not provided when writing CRAM file {}",
        directory.uri("a.cram")
    );
    assert_eq!(
        lines(&held),
        [
            first.as_str(),
            "Will attempt to use a default reference or download as set by defaults:",
            "Default REFERENCE_FASTA (-Dsamjdk.reference_fasta): null",
            "Default USE_CRAM_REF_DOWNLOAD (-Dsamjdk.use_cram_ref_download): false",
        ]
        .map(|line| format!("SAMFileWriterFactory\t{line}"))
    );
}

#[cfg(unix)]
#[test]
fn a_device_gets_no_side_files() {
    let directory = Directory::new("device");
    let link = |name: &str| {
        let path = directory.0.join(name);
        std::os::unix::fs::symlink("/dev/null", &path).unwrap();
        path
    };
    let held = hold();
    let mut factory = SAMFileWriterFactory::new();
    factory.setCreateIndex(true).setCreateMd5File(true);
    let writer = factory.makeWriter(SAMFileHeader::new(), true, link("a.bam"), None);
    writer.unwrap().close().unwrap();
    let expected = ["MD5 file", "index"].map(|product| {
        format!(
            "SAMFileWriterFactory\tCannot create {product} for BAM because output file is not a regular file: {}",
            directory.uri("a.bam")
        )
    });
    assert_eq!(lines(&held), expected);
    let mut names: Vec<_> = std::fs::read_dir(&directory.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["a.bam"]);
}

#[test]
fn a_stream_of_an_unknown_format_counts_as_sam() {
    let directory = Directory::new("stream");
    let path = directory.0.join("a.sam");
    std::fs::write(&path, "@HD\tVN:1.6\n").unwrap();
    let held = hold();
    let factory = SamReaderFactory::makeDefault();
    drop(factory.open(&path).unwrap());
    assert_eq!(lines(&held), [""; 0]);
    let resource = SamInputResource::of(&directory.uri("a.sam"));
    drop(factory.openResource(resource).unwrap());
    assert_eq!(
        lines(&held),
        ["SamReaderFactory\tUnable to detect file format from input URL or stream, assuming SAM format."]
    );
}

#[test]
fn a_header_warns_once_about_its_group_order() {
    let held = hold();
    let mut header = SAMFileHeader::new();
    assert_eq!(header.getGroupOrder(), GroupOrder::none);
    header.setAttribute("GO", Some("query")).unwrap();
    assert_eq!(header.getGroupOrder(), GroupOrder::query);
    assert_eq!(lines(&held), [""; 0]);
    header.setAttribute("GO", Some("name")).unwrap();
    let copy = header.duplicate();
    for header in [&header, &header, &copy] {
        assert_eq!(header.getGroupOrder(), GroupOrder::none);
    }
    let line = "SAMFileHeader\tFound non conforming header GO tag: name. Treating as 'none'.";
    assert_eq!(lines(&held), [line; 2]);
    // Another value is looked at anew, also if it is the same.
    header.setAttribute("GO", Some("name")).unwrap();
    assert_eq!(header.getGroupOrder(), GroupOrder::none);
    assert_eq!(lines(&held), [line]);
}

#[test]
fn a_merger_of_sbi_indexes_warns_once_about_the_granularity() {
    let held = hold();
    let mut merger = SBIIndexMerger::new(Vec::new(), 0).unwrap();
    let mut warnings = Vec::new();
    for granularity in [2, 2, 3, 2] {
        let header = SBIIndexHeader::new(10, vec![0; 16], vec![0; 16], 1, granularity);
        let index = SBIIndex::new(header, vec![0, 10 << 16]).unwrap();
        merger.processIndex(&index, 10).unwrap();
        warnings.push(lines(&held));
    }
    let line = "SBIIndexMerger\tDifferent granularities so setting to 0 (unspecified)";
    assert_eq!(warnings, [vec![], vec![], vec![line.to_owned()], vec![]]);
}

#[test]
fn a_gff3_directive_without_a_meaning_is_named() {
    let held = hold();
    let mut codec = Gff3Codec::new();
    for line in [
        "##gff-version 3",
        "##sequence-region chr1 1 100",
        "##species human",
        "#comment",
        "##gff-version 4",
        "###",
    ] {
        assert!(codec.decodeLine(line).unwrap().is_none(), "{line}");
    }
    let expected = ["##species human", "##gff-version 4"]
        .map(|line| format!("Gff3Codec\tignoring directive {line}"));
    assert_eq!(lines(&held), expected);
}

#[test]
fn an_unknown_sort_order_is_named_if_the_stringency_is_lenient() {
    let held = hold();
    let expected =
        "SAMTextHeaderCodec\tFound non-conforming header SO tag: up. Treating as 'unknown'.";
    for (stringency, expected) in [
        (ValidationStringency::SILENT, vec![]),
        (ValidationStringency::LENIENT, vec![expected]),
    ] {
        let mut codec = SAMTextHeaderCodec::new();
        codec.setValidationStringency(stringency).unwrap();
        let mut reader = StringLineReader::new("@HD\tVN:1.6\tSO:up\n");
        let header = codec.decode(&mut reader, None).unwrap();
        assert_eq!(header.getSortOrder(), SortOrder::unknown);
        assert_eq!(lines(&held), expected);
    }
}

#[test]
fn a_merge_of_dictionaries_names_the_tags_that_differ() {
    let held = hold();
    let dictionary = |species: &str, md5: &str| {
        let mut sequence = SAMSequenceRecord::new("1", 100).unwrap();
        sequence.setAttribute("SP", Some(species));
        sequence.setAttribute("M5", Some(md5));
        SAMSequenceDictionary::fromSequences([sequence]).unwrap()
    };
    let merge = |second: &SAMSequenceDictionary| {
        let first = dictionary("a", "0");
        SAMSequenceDictionary::mergeDictionaries(&first, second, &["M5", "LN"])
    };
    assert!(merge(&dictionary("b", "0")).is_ok());
    let differ = "Found sequence entry for which tags differ: 1 and tag";
    let line = format!("SAMSequenceDictionary\t{differ} SP has the two values: a and b. Using a");
    assert_eq!(lines(&held), [line]);
    let error = merge(&dictionary("a", "1")).unwrap_err();
    assert_eq!(lines(&held), [format!("SAMSequenceDictionary\t{error}")]);
    assert!(error.starts_with(&format!("Cannot merge dictionaries. {differ} M5")));
}

/// Another program or writer has made the file longer in the meantime. The writers of the factory
/// don't look at the end of their file, those with a `File` do.
#[test]
fn only_a_bam_writer_with_a_file_looks_for_the_terminator() {
    let directory = Directory::new("terminator");
    let path = directory.0.join("a.bam");
    let grow = || std::fs::write(&path, vec![1; 1 << 20]).unwrap();

    let factory = SAMFileWriterFactory::new();
    let mut writer = factory
        .makeWriter(SAMFileHeader::new(), true, &path, None)
        .unwrap();
    grow();
    writer.close().unwrap();

    let mut writer = BAMFileWriter::fromFile(&path).unwrap();
    writer.setHeader(SAMFileHeader::new()).unwrap();
    grow();
    let error = writer.close().unwrap_err().to_string();
    let missing = "Terminator block not found after closing BGZF file";
    assert!(error.contains(missing), "{error}");

    let path = directory.0.join("a.vcf.gz");
    let mut writer = VariantContextWriterBuilder::new();
    writer.clearOptions().setOutputPath(&path).unwrap();
    let mut writer = writer.build().unwrap();
    writer.writeHeader(&VCFHeader::new()).unwrap();
    std::fs::write(&path, vec![1; 1 << 20]).unwrap();
    let error = writer.close().unwrap_err();
    let error = throwable(&error).unwrap();
    let path = path.display();
    let expected = format!("RuntimeIOException: Unable to close index for file://{path}");
    assert!(error.toString().ends_with(&expected), "{error}");
    let cause = throwable(error.source().unwrap()).unwrap();
    let expected = format!("java.io.IOException: {missing} {path}");
    assert_eq!(cause.toString(), expected);
}

/// A factory takes a null as its stringency. The first header is where it fails.
#[test]
fn a_null_stringency_fails_with_the_header() {
    let open = |policy: Option<ValidationStringency>| {
        let mut factory = SamReaderFactory::make();
        factory.setValidationStringency(policy);
        let sam = SamInputResource::ofInputStream(&b"@HD\tVN:1.6\n"[..]);
        factory.openResource(sam).map(|_| ())
    };
    open(Some(ValidationStringency::STRICT)).unwrap();
    let error = open(None).unwrap_err();
    assert_eq!(error.to_string(), "null validationStringency not allowed");
}

/// A BAM file without its blocks, and the places where its records start and the last one ends.
fn plain_bam(directory: &Directory, comments: usize, records: usize) -> (Vec<u8>, Vec<usize>) {
    let path = directory.0.join("plain.bam");
    let mut header = SAMFileHeader::new();
    for i in 0..comments {
        header.addComment(format!("comment {i}").as_str());
    }
    let factory = SAMFileWriterFactory::new();
    let mut writer = factory.makeWriter(header, true, &path, None).unwrap();
    for i in 0..records {
        let mut record = SAMRecord::new(None);
        record.setReadName(format!("r{i}").as_str());
        record.setReadString("ACGT".repeat(i % 40).as_str());
        record.setBaseQualities(vec![30; 4 * (i % 40)]);
        record.setReadUnmappedFlag(true);
        writer.addAlignment(record).unwrap();
    }
    writer.close().unwrap();
    let mut plain = Vec::new();
    let mut stream = BlockCompressedInputStream::fromFile(&path).unwrap();
    stream.read_to_end(&mut plain).unwrap();
    let number = |at: usize| i32::from_le_bytes(plain[at..at + 4].try_into().unwrap()) as usize;
    let mut at = 8 + number(4);
    assert_eq!(number(at), 0, "sequences");
    at += 4;
    let mut starts = vec![at];
    while at < plain.len() {
        at += 4 + number(at);
        starts.push(at);
    }
    assert_eq!(starts.len(), records + 1);
    (plain, starts)
}

/// Blocks with these pieces of the data, without one at the end. An empty piece is an empty block.
fn blocks<'a>(pieces: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
    let mut file = Vec::new();
    for piece in pieces {
        let mut block = Vec::new();
        let mut stream = BlockCompressedOutputStream::new(&mut block, None).unwrap();
        stream.write_all(piece).unwrap();
        stream.close().unwrap();
        drop(stream);
        if !piece.is_empty() {
            block.truncate(block.len() - EMPTY.len());
        }
        file.extend(block);
    }
    file
}

/// The warning goes to `System.err`, not to the log, but keeps its place among the messages.
#[test]
fn an_old_index_is_named_in_its_turn() {
    let directory = Directory::new("old-index");
    let path = directory.0.join("a.bam");
    let mut header = SAMFileHeader::new();
    header.setSortOrder(SortOrder::coordinate);
    let mut factory = SAMFileWriterFactory::new();
    factory.setCreateIndex(true);
    let mut writer = factory.makeBAMWriter(header, true, &path).unwrap();
    writer.close().unwrap();
    let index = path.with_extension("bai");
    let open = || {
        let factory = SamReaderFactory::makeDefault();
        let reader = factory.openResource(SamInputResource::ofPath(&path));
        assert!(reader.unwrap().hasIndex());
    };
    let log = Log::getInstance("Reader");
    let held = hold();
    let warning = format!(
        "WARNING: BAM index file {} is older than BAM {}",
        index.display(),
        path.display()
    );
    for (age, expected) in [(4, None), (60, Some(warning))] {
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
        let file = std::fs::File::options().write(true).open(&index).unwrap();
        file.set_modified(time).unwrap();
        log.info(["before"]);
        open();
        log.info(["after"]);
        let mut all = vec!["Reader\tbefore".to_owned(), "Reader\tafter".to_owned()];
        all.splice(1..1, expected);
        assert_eq!(lines(&held), all, "{age}");
    }
}

#[test]
fn the_records_of_a_bam_file_are_counted_without_an_index() {
    let directory = Directory::new("count");
    let path = directory.0.join("a.bam");
    let count = |bytes: &[u8]| {
        std::fs::write(&path, bytes).unwrap();
        BamFileIoUtils::count_records(&path).map_err(|e| e.kind())
    };
    // The number of the ordinary reader, which stops at an empty block between two records
    let read = || {
        let mut reader = SamReaderFactory::makeDefault()
            .setValidationStringency(ValidationStringency::SILENT)
            .open(&path)
            .unwrap();
        let records = reader.iterator().unwrap();
        let mut count = 0;
        for record in records {
            record.unwrap();
            count += 1;
        }
        count
    };
    let (plain, starts) = plain_bam(&directory, 10, 300);
    let (head, body) = plain.split_at(starts[0]);
    let middle = starts[100] - starts[0];
    let (before, after) = body.split_at(middle);
    let none: &[u8] = &[];
    for (name, pieces, read_by_htsjdk) in [
        ("no records", vec![head, none], 0),
        ("one block", vec![&plain[..], none], 300),
        ("no block at the end", vec![&plain[..]], 300),
        (
            "an empty one in the header",
            vec![&head[..9], none, &head[9..], body, none],
            300,
        ),
        ("one behind the header", vec![head, none, body, none], 300),
        (
            "one in a length",
            vec![head, &body[..middle + 2], none, &body[middle + 2..], none],
            300,
        ),
        (
            "one in a record",
            vec![head, &body[..middle + 9], none, &body[middle + 9..], none],
            300,
        ),
        (
            "one between records",
            vec![head, before, none, after, none],
            100,
        ),
        (
            "several in a row",
            vec![head, before, none, none, none, after, none],
            100,
        ),
        (
            "several at the end",
            vec![&plain[..], none, none, none],
            300,
        ),
    ] {
        let expected = (pieces.concat().len() > head.len()) as i64 * 300;
        assert_eq!(count(&blocks(pieces)), Ok(expected), "{name}");
        assert_eq!(read(), read_by_htsjdk, "{name}");
    }
    for (comments, records, size) in [(3, 40, 1), (10, 300, 7), (9000, 5000, 65280)] {
        let (plain, starts) = plain_bam(&directory, comments, records);
        assert_eq!(
            count(&blocks(plain.chunks(size))),
            Ok(records as i64),
            "{size}"
        );
        assert_eq!(read(), records, "{size}");
        // An empty block after each piece, also in lengths and between records
        let pieces = plain.chunks(size).flat_map(|piece| [piece, none]);
        assert_eq!(count(&blocks(pieces)), Ok(records as i64), "{size}");
        // One record less
        let less = [&plain[..starts[7]], &plain[starts[8]..]].concat();
        assert_eq!(
            count(&blocks(less.chunks(size))),
            Ok(records as i64 - 1),
            "{size}"
        );
    }
    // What follows an empty block at the end is no record: the count ends there
    let whole = blocks([&plain[..], none]);
    let text = blocks([&b"some text that is no record at all"[..], none]);
    for tail in [&b"text"[..], &[0; 100], &whole, &text, &whole[..20]] {
        assert_eq!(count(&[&whole[..], tail].concat()), Ok(300), "{tail:?}");
        assert_eq!(read(), 300, "{tail:?}");
    }
    // Without such a block it is damage
    let open = blocks([&plain[..]]);
    for tail in [&b"text that is no block"[..], &text, &whole] {
        assert!(count(&[&open[..], tail].concat()).is_err(), "{tail:?}");
    }
    assert!(count(&open[..open.len() / 2]).is_err());
    assert!(count(&blocks([&plain[..starts[9] + 20], none])).is_err());
}

#[test]
fn an_empty_block_is_named_only_if_data_follow() {
    let directory = Directory::new("empty");
    let (plain, starts) = plain_bam(&directory, 1, 10);
    let (before, after) = plain.split_at(starts[4]);
    let none: &[u8] = &[];
    for (name, pieces, tail, warned) in [
        ("end", vec![before, after, none], &b""[..], false),
        ("ends", vec![before, after, none, none, none], b"", false),
        ("middle", vec![before, none, after, none], b"", true),
        ("middles", vec![before, none, none, after, none], b"", true),
        ("tail", vec![before, after, none, none], b"other data", true),
    ] {
        let path = directory.0.join(format!("{name}.bam"));
        std::fs::write(&path, [&blocks(pieces)[..], tail].concat()).unwrap();
        let held = hold();
        let mut reader = SamReaderFactory::makeDefault().open(&path).unwrap();
        let count = reader.iterator().unwrap().count();
        assert_eq!(
            count,
            if name.starts_with("middle") { 4 } else { 10 },
            "{name}"
        );
        let found = lines(&held)
            .iter()
            .filter(|line| line.contains("goes on behind an empty"))
            .count();
        assert_eq!(found, warned as usize, "{name}");
    }
}

#[test]
fn missing_bam_index_has_timestamp_zero() {
    use crate::htsjdk::samtools::{util::BlockGunzipper, BAMFileReader, DefaultSAMRecordFactory};
    use std::{
        fs::File,
        sync::Arc,
        time::{Duration, UNIX_EPOCH},
    };
    let directory = Directory::new("missing-index");
    let path = directory.0.join("a.bam");
    let index = directory.0.join("missing.bai");
    SAMFileWriterFactory::new()
        .makeWriter(SAMFileHeader::new(), true, &path, None)
        .unwrap()
        .close()
        .unwrap();
    let held = hold();
    for (micros, warn) in [(5_000_999, false), (5_001_000, true)] {
        File::open(&path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_micros(micros))
            .unwrap();
        BAMFileReader::withOptions(
            &path,
            Some(&index),
            false,
            ValidationStringency::SILENT,
            Arc::new(DefaultSAMRecordFactory::new()),
            BlockGunzipper::getDefaultInflaterFactory(),
        )
        .unwrap();
        assert_eq!(
            lines(&held)
                .iter()
                .any(|s| s.starts_with("WARNING: BAM index file ")),
            warn
        );
    }
}
