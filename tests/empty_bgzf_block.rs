//! Joining BGZF text files leaves an empty block between them. Native
//! text reads continue past it. Binary readers retain the block boundary.

use base64::{engine::general_purpose::STANDARD, Engine};
use ruhtsjdk::htsjdk::samtools::{
    fastq::FastqReader,
    seekablestream::SeekableMemoryStream,
    util::{
        AsyncBlockCompressedInputStream, BinaryCodec, BlockCompressedInputStream,
        BlockCompressedOutputStream, BlockCompressedStreamConstants, BlockGunzipper, GZIIndex,
        HttpError, HttpRequest, HttpResponse, HttpTransport,
    },
    BAMFileReader, BAMFileWriter, BAMRecordCodec, BAMSBIIndexer, BamFileIoUtils,
    DefaultSAMRecordFactory, HtsgetBAMFileReader, SAMFileHeader, SAMTextReader, SamInputResource,
    SamReader, SamReaderFactory, SamReaderType, ValidationStringency,
};
use ruhtsjdk::htsjdk::tribble::{
    bed::BEDCodec,
    example::ExampleBinaryCodec,
    index::{tabix::TabixIndex, FactoryCodec, IndexFactory},
    readers::TabixReader,
    util::TabixUtils,
    FeatureCodec, FeatureReader, TabixFeatureReader,
};
use std::{
    io::{self, Cursor, Read, Write},
    sync::{mpsc, Arc},
    time::Duration,
};

const EMPTY: &[u8] = &BlockCompressedStreamConstants::EMPTY_GZIP_BLOCK;

/// One complete file: its blocks and the empty one at the end.
fn file(text: impl AsRef<[u8]>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut output = BlockCompressedOutputStream::new(&mut bytes, None).unwrap();
    output.write_all(text.as_ref()).unwrap();
    output.close().unwrap();
    drop(output);
    bytes
}

fn blocks(text: impl AsRef<[u8]>) -> Vec<u8> {
    let bytes = file(text);
    bytes.strip_suffix(EMPTY).unwrap().to_vec()
}

/// Everything that each of the two readers gives, with its error if it has one.
fn read_all(bytes: &[u8]) -> [(String, Option<String>); 2] {
    fn all(mut input: impl Read) -> (String, Option<String>) {
        let mut data = Vec::new();
        let error = input.read_to_end(&mut data).err().map(|e| e.to_string());
        (String::from_utf8(data).unwrap(), error)
    }
    [
        all(BlockCompressedInputStream::new(bytes).withTextReads()),
        all(AsyncBlockCompressedInputStream::new(Cursor::new(bytes.to_vec())).withTextReads()),
    ]
}

fn assert_whole(bytes: &[u8], text: &str) {
    for (data, error) in read_all(bytes) {
        assert_eq!((data.as_str(), error), (text, None));
    }
}

#[test]
fn data_behind_empty_blocks_is_read() {
    let (first, second) = (blocks("first\n"), blocks("second\n"));
    for count in 1..4 {
        let empty = EMPTY.repeat(count);
        let start = [&empty[..], &first, &second, EMPTY].concat();
        assert_whole(&start, "first\nsecond\n");
        let middle = [&first[..], &empty, &second, EMPTY].concat();
        assert_whole(&middle, "first\nsecond\n");
        let no_terminator = [&first[..], &empty, &second].concat();
        assert_whole(&no_terminator, "first\nsecond\n");
        let end = [&first[..], &second, &empty, EMPTY].concat();
        assert_whole(&end, "first\nsecond\n");
        assert_whole(&empty, "");
    }
    assert_whole(&[], "");
}

#[test]
fn damage_behind_an_empty_block_is_an_error() {
    let (first, second) = (blocks("first\n"), blocks("second\n"));
    let cut = [&first[..], EMPTY, &second[..second.len() - 1]].concat();
    for (data, error) in read_all(&cut) {
        assert_eq!(data, "first\n");
        assert!(error.unwrap().starts_with("Premature end of file: "));
    }
    let text = [&first[..], EMPTY, &[0; 18]].concat();
    for (data, error) in read_all(&text) {
        assert_eq!(data, "first\n");
        assert!(error
            .unwrap()
            .starts_with("Unexpected compressed block length"));
    }
}

/// The methods of the Java class still stop there, as they do in HTSJDK.
#[test]
fn java_methods_keep_their_result_at_an_empty_block() {
    let bytes = [blocks("first\n"), file(""), file("second\n")].concat();
    let mut input = BlockCompressedInputStream::new(&bytes[..]);
    let mut buffer = [0; 100];
    assert_eq!(input.readBuffer(&mut buffer).unwrap(), 6);
    assert_eq!(input.available().unwrap(), 7);
    assert_eq!(input.readBuffer(&mut buffer).unwrap(), 7);
    assert_eq!(input.readBuffer(&mut buffer).unwrap(), -1);

    let bytes = [file("first\n"), file("")].concat();
    let mut input = BlockCompressedInputStream::new(&bytes[..]);
    assert_eq!(input.readRange(&mut buffer, 0, 6).unwrap(), 6);
    assert_eq!(input.available().unwrap(), 0);
}

#[test]
fn joined_sam_files_give_all_records() {
    let records = |names: std::ops::Range<usize>| -> String {
        names
            .map(|i| format!("r{i}\t4\t*\t0\t0\t*\t*\t0\t0\tACGT\t????\n"))
            .collect()
    };
    let first = format!("@HD\tVN:1.6\tSO:unsorted\n{}", records(0..400));
    // The second part contains records only. A second @HD is invalid here.
    let bytes = [file(&first), file(records(400..800))].concat();
    let input = SamInputResource::ofInputStream(Cursor::new(bytes));
    let mut reader = SamReaderFactory::makeDefault().openResource(input).unwrap();
    let names: Vec<_> = reader
        .iterator()
        .unwrap()
        .map(|r| r.unwrap().getReadName().unwrap().to_owned())
        .collect();
    assert_eq!(names.len(), 800);
    assert_eq!(names[799], "r799");
}

const HEADER: &str = "@HD\tVN:1.6\tSO:unsorted\n";
const RECORD: &str = "r0\t4\t*\t0\t0\t*\t*\t0\t0\tACGT\t????\n";

fn sam_text(size: Option<usize>, newline: bool) -> String {
    let mut text = HEADER.to_owned();
    if let Some(size) = size {
        text.push_str("@CO\t");
        text.push_str(&"x".repeat(size - text.len() - 1 - 3 * RECORD.len()));
        text.push('\n');
    }
    for i in 0..3 {
        text.push_str(&RECORD.replace("r0", &format!("r{i}")));
    }
    if !newline {
        text.pop();
    }
    text
}

fn sam_names(input: impl Read) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut reader = SAMTextReader::new(
        input,
        ValidationStringency::STRICT,
        Arc::new(DefaultSAMRecordFactory::new()),
    )?;
    let mut names = Vec::new();
    for record in reader.getIterator()? {
        names.push(record?.getReadName().unwrap().to_owned());
    }
    Ok(names)
}

#[test]
fn only_short_headers_after_empty_blocks_end_text_input() {
    for n in 1..=18 {
        for tail in [&[b'x'; 18][..n], &EMPTY[..n]] {
            for empty in [false, true] {
                let text = sam_text(None, true);
                let mut bytes = if empty { file(&text) } else { blocks(&text) };
                bytes.extend_from_slice(tail);
                for (data, error) in read_all(&bytes) {
                    assert_eq!(data, text);
                    assert_eq!(error.is_none(), empty && n < 18, "{n}, {empty}");
                }
            }
        }
    }
}

#[test]
fn sam_keeps_the_last_record_before_a_short_tail() {
    for (size, newline) in [
        (None, true),
        (None, false),
        (Some(8192), true),
        (Some(131072), true),
    ] {
        let text = sam_text(size, newline);
        for n in [1, 17, 18] {
            let bytes = [file(&text), vec![b'x'; n]].concat();
            for result in [
                sam_names(BlockCompressedInputStream::new(&bytes[..]).withTextReads()),
                sam_names(
                    AsyncBlockCompressedInputStream::new(Cursor::new(bytes.clone()))
                        .withTextReads(),
                ),
            ] {
                if n < 18 {
                    assert_eq!(result.unwrap(), ["r0", "r1", "r2"]);
                } else {
                    assert!(result.is_err());
                }
            }
        }
    }
}

#[test]
fn java_reads_still_report_a_short_header_after_an_empty_block() {
    let bytes = [EMPTY, b"x"].concat();
    let mut sync = BlockCompressedInputStream::new(&bytes[..]);
    let mut asynchronous = AsyncBlockCompressedInputStream::new(Cursor::new(bytes.clone()));
    assert_eq!(sync.readBuffer(&mut [0; 1]).unwrap(), -1);
    assert_eq!(asynchronous.readBuffer(&mut [0; 1]).unwrap(), -1);
    for error in [
        sync.available().unwrap_err(),
        asynchronous.available().unwrap_err(),
    ] {
        assert!(error.to_string().starts_with("Incorrect header size"));
    }
}

#[test]
fn native_read_recognizes_an_empty_block_loaded_by_available() {
    let bytes = [EMPTY, b"x"].concat();
    let mut sync = BlockCompressedInputStream::new(&bytes[..]).withTextReads();
    let mut asynchronous =
        AsyncBlockCompressedInputStream::new(Cursor::new(bytes.clone())).withTextReads();
    assert_eq!(sync.available().unwrap(), 0);
    assert_eq!(asynchronous.available().unwrap(), 0);
    assert_eq!(Read::read(&mut sync, &mut [0; 1]).unwrap(), 0);
    assert_eq!(Read::read(&mut asynchronous, &mut [0; 1]).unwrap(), 0);
}

#[test]
fn a_second_sam_header_is_a_parse_error() {
    let segment = file(sam_text(None, true));
    let joined = segment.repeat(2);
    let err = sam_names(BlockCompressedInputStream::new(&joined[..]).withTextReads()).unwrap_err();
    assert!(err.to_string().contains("Error parsing text SAM file"));
}

#[test]
fn async_returns_physical_eof_before_later_data_or_error() {
    struct Source(usize);
    impl Read for Source {
        fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            match self.0 {
                1 | 3 => Ok(0),
                2 => (&blocks("a")[..]).read(dst),
                4 => Err(io::ErrorKind::WouldBlock.into()),
                _ => Ok(0),
            }
        }
    }
    let mut input = AsyncBlockCompressedInputStream::new(Source(0)).withTextReads();
    let mut buf = [0; 1];
    assert_eq!(Read::read(&mut input, &mut buf).unwrap(), 0);
    assert_eq!(Read::read(&mut input, &mut buf).unwrap(), 1);
    assert_eq!(buf, *b"a");
    assert_eq!(Read::read(&mut input, &mut buf).unwrap(), 0);
    assert_eq!(
        Read::read(&mut input, &mut buf).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn async_foreground_does_not_wait_for_a_second_source_read() {
    struct Gate(Option<mpsc::Receiver<()>>, Option<Vec<u8>>);
    impl Read for Gate {
        fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
            if let Some(first) = self.1.take() {
                return first.as_slice().read(dst);
            }
            if let Some(release) = self.0.take() {
                let _ = release.recv();
            }
            Ok(0)
        }
    }
    for (first, n) in [(blocks("a"), 1), (vec![], 0)] {
        let (release, wait) = mpsc::channel();
        let (ready, result) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut input =
                AsyncBlockCompressedInputStream::new(Gate(Some(wait), Some(first))).withTextReads();
            ready.send(Read::read(&mut input, &mut [0; 8])).unwrap();
        });
        let received = result.recv_timeout(Duration::from_secs(3));
        drop(release);
        thread.join().unwrap();
        assert_eq!(received.unwrap().unwrap(), n);
    }
}

/// A legal header and one unmapped record, before BGZF compression.
fn bam_parts() -> (Vec<u8>, Vec<u8>) {
    let sam = format!("{HEADER}{RECORD}");
    let mut reader = SAMTextReader::new(
        sam.as_bytes(),
        ValidationStringency::STRICT,
        Arc::new(DefaultSAMRecordFactory::new()),
    )
    .unwrap();
    let mut header = Vec::new();
    BAMFileWriter::writeBinaryHeader(
        &mut BinaryCodec::fromOutputStream(&mut header),
        reader.getFileHeader(),
    )
    .unwrap();
    let mut codec = BAMRecordCodec::new(None);
    let mut record = Vec::new();
    let mut r = reader.getIterator().unwrap().next().unwrap().unwrap();
    codec.encodeTo(&mut r, &mut record).unwrap();
    (header, record)
}

#[test]
fn empty_block_after_bam_magic_ends_the_header() {
    let (header, record) = bam_parts();
    for offset in [4, 5] {
        let bytes = [
            file(&header[..offset]),
            file([&header[offset..], &record].concat()),
        ]
        .concat();
        for asynchronous in [false, true] {
            let mut factory = SamReaderFactory::makeDefault();
            factory.setUseAsyncIo(asynchronous);
            let input = SamInputResource::ofOwnedInputStream(Cursor::new(bytes.clone()));
            let err = factory.openResource(input).err().unwrap();
            assert!(err.to_string().contains("Premature EOF"));
        }
    }
}

#[test]
fn sbi_rejects_a_split_bam_header() {
    let bytes = split_header();
    let stream = SeekableMemoryStream::new(bytes, None);
    let err = BAMSBIIndexer::createIndexFromStream(stream, Vec::new(), 100).unwrap_err();
    assert!(err.to_string().contains("Premature EOF"));
}

fn with_file(name: &str, bytes: &[u8], check: impl FnOnce(&std::path::Path)) {
    struct TempFile(std::path::PathBuf);
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let path = std::env::temp_dir().join(format!("bgzf-{}-{name}", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    let temp = TempFile(path);
    file.write_all(bytes).unwrap();
    drop(file);
    check(&temp.0);
}

#[test]
fn block_copy_rejects_a_split_bam_header() {
    let bytes = split_header();
    with_file("split.bam", &bytes, |path| {
        let err = BamFileIoUtils::blockCopyBamFile(path, Vec::new(), true, false).unwrap_err();
        assert!(err.to_string().contains("Premature EOF"));
    });
}

fn htsget(bytes: &[u8], asynchronous: bool) -> Result<HtsgetBAMFileReader, String> {
    struct Ticket(Vec<u8>);
    impl HttpTransport for Ticket {
        fn execute(&self, _: HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            Ok(HttpResponse::new(
                200,
                "OK",
                vec![],
                Cursor::new(self.0.clone()),
            ))
        }
    }
    let url = format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(bytes)
    );
    let ticket = serde_json::json!({"htsget":{"format":"BAM","urls":[{"url":url}]}});
    HtsgetBAMFileReader::withTransport(
        "https://example.invalid/data",
        false,
        ValidationStringency::STRICT,
        Arc::new(DefaultSAMRecordFactory::new()),
        asynchronous,
        BlockGunzipper::getDefaultInflaterFactory(),
        Arc::new(Ticket(ticket.to_string().into_bytes())),
    )
    .map_err(|error| error.to_string())
}

#[test]
fn htsget_stops_at_an_empty_block_after_the_first_record() {
    let (mut header, record) = bam_parts();
    header.extend_from_slice(&record);
    let bytes = [file(header), file(record)].concat();
    for asynchronous in [false, true] {
        let mut reader = htsget(&bytes, asynchronous).unwrap();
        let mut records = reader.getIterator().unwrap();
        records.next().unwrap().unwrap();
        assert!(records.next().is_none());
    }
}

fn split_tabix() -> Vec<u8> {
    let mut header = b"TBI\x01".to_vec();
    for field in [1i32, 2, 1, 2, 0, 35, 0, 2] {
        header.extend_from_slice(&field.to_le_bytes());
    }
    [file(header), file(b"1\0\0\0\0\0\0\0\0\0")].concat()
}

#[test]
fn tabix_names_cannot_start_after_an_empty_block() {
    let bytes = split_tabix();
    with_file("names.tbi", &bytes, |path| {
        for result in [TabixIndex::fromFile(path), TabixIndex::fromPath(path)] {
            assert_eq!(
                result.err().unwrap().to_string(),
                "Premature end of file reading Tabix header"
            );
        }
        assert!(IndexFactory::loadIndex(path.to_str().unwrap()).is_err());
        assert!(TabixUtils::getSequenceDictionary(path).is_err());
        assert!(TabixReader::fromStreams(
            "data",
            SeekableMemoryStream::new(vec![], None),
            SeekableMemoryStream::new(&bytes, None)
        )
        .is_err());
    });
}

#[test]
fn fastq_from_block_compressed_reads_through_empty_blocks() {
    for count in [1, 3] {
        let bytes = [
            blocks("@a\nAC\n+\n??\n"),
            EMPTY.repeat(count),
            file("@b\nGT\n+\n??\n"),
        ]
        .concat();
        let mut reader = FastqReader::fromBlockCompressed(
            None,
            BlockCompressedInputStream::new(&bytes[..]),
            false,
        )
        .unwrap();
        for name in ["a", "b"] {
            assert_eq!(reader.next().unwrap().unwrap().getReadName(), Some(name));
        }
        assert!(reader.next().is_none());
    }
}

#[test]
fn binary_readers_keep_the_boundary_even_after_type_erasure() {
    fn check(index: impl Read, record: impl Read, split: impl Read, int: impl Read) {
        assert_eq!(
            TabixIndex::fromInputStream(index)
                .err()
                .unwrap()
                .to_string(),
            "Premature end of file reading Tabix header"
        );
        let codec = BAMRecordCodec::new(None);
        assert!(codec.decodeFrom(record).unwrap().is_none());
        assert!(codec
            .decodeFrom(split)
            .err()
            .unwrap()
            .to_string()
            .contains("Premature EOF"));
        assert!(BinaryCodec::fromInputStream(int)
            .readInt()
            .unwrap_err()
            .to_string()
            .contains("Premature EOF"));
    }
    let (_, record) = bam_parts();
    let before = [EMPTY, &file(&record)].concat();
    let inside = [file(&record[..5]), file(&record[5..])].concat();
    let int = [EMPTY, &file(42i32.to_le_bytes())].concat();
    let index = split_tabix();
    macro_rules! both {
        ($stream:ident) => {{
            let open = |data: &[u8]| $stream::new(Cursor::new(data.to_vec()));
            let boxed = |data: &[u8]| Box::new(open(data)) as Box<dyn Read>;
            check(open(&index), open(&before), open(&inside), open(&int));
            check(boxed(&index), boxed(&before), boxed(&inside), boxed(&int));
        }};
    }
    both!(BlockCompressedInputStream);
    both!(AsyncBlockCompressedInputStream);
}

fn split_header() -> Vec<u8> {
    let (header, record) = bam_parts();
    [file(&header[..4]), file([&header[4..], &record].concat())].concat()
}

#[test]
fn file_open_rejects_a_split_bam_header() {
    with_file("file.bam", &split_header(), |path| {
        for asynchronous in [false, true] {
            let err = BAMFileReader::withAsyncOptions(
                path,
                None,
                false,
                asynchronous,
                ValidationStringency::STRICT,
                Arc::new(DefaultSAMRecordFactory::new()),
                BlockGunzipper::getDefaultInflaterFactory(),
            )
            .err()
            .unwrap();
            assert!(err.to_string().contains("Premature EOF"));
        }
    });
}

#[test]
fn reheader_fails_before_creating_output() {
    with_file("reheader.bam", &split_header(), |path| {
        let out = path.with_extension("out.bam");
        let err = BamFileIoUtils::reheaderBamFileWithOptions(
            &SAMFileHeader::new(),
            path,
            &out,
            false,
            false,
        )
        .unwrap_err();
        assert!(err.to_string().contains("Premature EOF"));
        assert!(!out.exists());
    });
}

#[test]
fn htsget_rejects_a_split_header_in_the_initial_response() {
    for asynchronous in [false, true] {
        let err = htsget(&split_header(), asynchronous).err().unwrap();
        assert!(err.contains("Premature EOF"));
    }
}

#[test]
fn binary_feature_factory_stops_before_a_record_after_empty_members() {
    let bytes = [
        blocks("# BinaryTestFeature\n"),
        EMPTY.repeat(3),
        file(b"\0\x01x\0\0\0\x01\0\0\0\x02"),
    ]
    .concat();
    let mut codec = ExampleBinaryCodec::new();
    let mut reader = codec
        .makeFactoryBgzfSource(BlockCompressedInputStream::new(Cursor::new(bytes)))
        .unwrap();
    codec.readHeader(&mut reader).unwrap();
    assert!(codec.isDone(&mut reader).unwrap());
}

#[test]
fn full_feature_scan_reads_through_three_empty_members() {
    let bytes = [blocks("1\t0\t1\n"), EMPTY.repeat(3), file("1\t2\t3\n")].concat();
    let mut index = b"TBI\x01".to_vec();
    for field in [1i32, 65536, 1, 2, 3, 35, 0, 2] {
        index.extend_from_slice(&field.to_le_bytes());
    }
    index.extend_from_slice(b"1\0\0\0\0\0\0\0\0\0");
    with_file("pair.bed.gz", &bytes, |path| {
        with_file("pair.bed.gz.tbi", &file(index), |index| {
            let mut reader = TabixFeatureReader::withIndex(
                path.to_str().unwrap(),
                index.to_str(),
                BEDCodec::new(),
            )
            .unwrap();
            assert_eq!(reader.iterator().unwrap().map(Result::unwrap).count(), 2);
        });
    });
}

#[test]
fn seek_to_a_new_empty_member_can_reach_data() {
    let bytes = [EMPTY, &file("abc")].concat();
    let mut input =
        BlockCompressedInputStream::fromSeekable(SeekableMemoryStream::new(bytes, None));
    input.seek(0).unwrap();
    assert_eq!(input.read().unwrap(), i32::from(b'a'));
}

#[test]
fn failed_seek_cannot_hide_a_second_error() {
    let good = blocks([1; 64]);
    let mut bad = good.clone();
    bad.last_chunk_mut::<4>().unwrap().fill(255);
    let bytes = [EMPTY, &good, &bad, b"!"].concat();
    let pos = ((EMPTY.len() + good.len()) as i64) << 16;
    macro_rules! check {
        ($stream:ident) => {{
            let mut input =
                $stream::fromSeekable(SeekableMemoryStream::new(bytes.clone(), Some("sample")))
                    .withTextReads();
            assert_eq!(input.available().unwrap(), 0);
            let error = input.seek(pos).unwrap_err();
            assert_eq!(
                error.to_string(),
                "sample has invalid uncompressedLength: -1"
            );
            let error = Read::read(&mut input, &mut [0; 8]).unwrap_err();
            assert_eq!(error.to_string(), "Incorrect header size for file: sample");
        }};
    }
    check!(BlockCompressedInputStream);
    check!(AsyncBlockCompressedInputStream);
}

#[test]
fn seeking_starts_a_new_sequence_even_on_a_cache_hit_or_bad_index_offset() {
    let bytes = [EMPTY, b"x"].concat();
    let index = GZIIndex::loadIndexFrom(None, &[0; 8][..]).unwrap();
    macro_rules! check {
        ($stream:ident) => {{
            for indexed in [false, true] {
                let mut input =
                    $stream::fromSeekable(SeekableMemoryStream::new(bytes.clone(), None))
                        .withTextReads();
                assert_eq!(input.available().unwrap(), 0);
                if indexed {
                    assert!(input.seekWithIndex(&index, -1).is_err());
                } else {
                    // The two decoders disagree on the validity of this pointer.
                    let _ = input.seek(0);
                }
                let error = Read::read(&mut input, &mut [0; 1]).unwrap_err();
                assert!(error.to_string().starts_with("Incorrect header size"));
            }
        }};
    }
    check!(BlockCompressedInputStream);
    check!(AsyncBlockCompressedInputStream);
}

/// One stored DEFLATE block uses five bytes plus the BGZF header and footer.
const STORED_SIZE: usize = 65536 - 18 - 5 - 8;

fn full_bam_member() -> Vec<u8> {
    let (_, record) = bam_parts();
    let comment = "x".repeat(STORED_SIZE - 12 - HEADER.len() - 5 - record.len());
    let text = format!("{HEADER}@CO\t{comment}\n");
    let mut data = Vec::new();
    BAMFileWriter::writeBinaryHeaderWithText(
        &mut BinaryCodec::fromOutputStream(&mut data),
        &SAMFileHeader::new(),
        &text,
    )
    .unwrap();
    data.extend(record);
    stored_member(&data)
}

fn stored_member(data: &[u8]) -> Vec<u8> {
    assert_eq!(data.len(), STORED_SIZE);
    let mut block = BlockCompressedStreamConstants::GZIP_BLOCK_PREAMBLE.to_vec();
    block.extend(u16::MAX.to_le_bytes());
    block.push(1);
    block.extend((STORED_SIZE as u16).to_le_bytes());
    block.extend((!(STORED_SIZE as u16)).to_le_bytes());
    block.extend(data);
    block.extend(crc32fast::hash(data).to_le_bytes());
    block.extend((STORED_SIZE as u32).to_le_bytes());
    assert_eq!(block.len(), 65536);
    block
}

fn factory_names(bytes: Vec<u8>) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let input = SamInputResource::ofInputStream(Cursor::new(bytes));
    let mut reader = SamReaderFactory::makeDefault().openResource(input)?;
    let mut names = Vec::new();
    for record in reader.iterator()? {
        names.push(record?.getReadName().unwrap().to_owned());
    }
    Ok(names)
}

#[test]
fn malformed_member_before_the_first_sam_line_is_an_error() {
    let bytes = [EMPTY, &[0; 18], &file(RECORD)].concat();
    let error = factory_names(bytes).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Unexpected compressed block length"),
        "{error}"
    );
}

fn assert_hidden_bam(bytes: Vec<u8>) {
    let input = SamInputResource::ofInputStream(Cursor::new(bytes));
    let mut reader = SamReaderFactory::makeDefault().openResource(input).unwrap();
    assert_eq!(reader.r#type().unwrap(), SamReaderType::SAM_TYPE);
    let mut records = reader.iterator().unwrap();
    let error = records
        .next()
        .expect("silent end")
        .expect_err("unexpected record");
    let message = error.to_string();
    assert!(message.contains("Error parsing text SAM file"), "{message}");
    assert!(message.contains("Line: BAM\x01"), "{message}");
    assert!(records.all(|r| r.is_err()));
}

#[test]
fn empty_members_before_or_inside_bam_magic_expose_the_whole_line_to_sam() {
    let (header, record) = bam_parts();
    let data = [header, record].concat();
    let parts = [
        blocks(&data[0..1]),
        blocks(&data[1..2]),
        blocks(&data[2..3]),
        file(&data[3..]),
    ];
    // Zero to three empties before each of the four magic bytes.
    for layout in 0..256 {
        let mut bytes = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            bytes.extend(EMPTY.repeat((layout >> (2 * i)) & 3));
            bytes.extend(part);
        }
        if layout == 0 {
            assert_eq!(factory_names(bytes).unwrap(), ["r0"]);
        } else {
            assert_hidden_bam(bytes);
        }
    }
}

#[test]
fn full_bam_member_is_binary_only_when_detected() {
    let bam = full_bam_member();
    assert_eq!(
        factory_names([bam.as_slice(), EMPTY].concat()).unwrap(),
        ["r0"]
    );
    for n in [1, 2, 3, 2341] {
        assert_hidden_bam([EMPTY.repeat(n), bam.clone(), EMPTY.to_vec()].concat());
    }
}

#[test]
fn sam_and_bam_magic_can_span_members_beyond_the_detection_window() {
    let (header, record) = bam_parts();
    for i in 1..4 {
        let split = [
            blocks(&header[..i]),
            EMPTY.repeat(2341),
            file([&header[i..], &record].concat()),
        ]
        .concat();
        assert_hidden_bam(split);
    }
    let text = [
        EMPTY.repeat(2341),
        blocks("BA"),
        EMPTY.repeat(3),
        file(RECORD.replace("r0", "M1")),
    ]
    .concat();
    assert_eq!(factory_names(text).unwrap(), ["BAM1"]);
}

struct CountingSource {
    data: Cursor<Vec<u8>>,
    limit: usize,
    calls: mpsc::Sender<(usize, usize)>,
}

impl Read for CountingSource {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let size = dst.len().min(self.limit);
        let n = self.data.read(&mut dst[..size])?;
        self.calls.send((dst.len(), n)).unwrap();
        Ok(n)
    }
}

#[test]
fn recognized_bam_keeps_the_original_source_reads() {
    let (header, record) = bam_parts();
    let small = blocks([header, record].concat());
    let full = full_bam_member();
    // Keep even speculative worker reads inside the final buffered chunk.
    let tail = EMPTY.repeat(4);
    let capacity = 128 * 1024;
    for asynchronous in [false, true] {
        let small_len = small.len() + tail.len();
        let mut single_bytes = vec![1; small_len];
        single_bytes.push(0);
        for (bam, limit, counts) in [
            (&small, capacity, vec![small_len, 0]),
            (&small, 1, single_bytes),
            (&full, capacity, vec![full.len() + tail.len()]),
            (&full, full.len(), vec![full.len(), tail.len()]),
        ] {
            let (calls, received) = mpsc::channel();
            let source = CountingSource {
                data: Cursor::new([bam.as_slice(), &tail].concat()),
                limit,
                calls,
            };
            let mut factory = SamReaderFactory::makeDefault();
            factory.setUseAsyncIo(asynchronous);
            let input = SamInputResource::ofOwnedInputStream(source);
            let mut reader = factory.openResource(input).unwrap();
            assert_eq!(reader.r#type().unwrap(), SamReaderType::BAM_TYPE);
            let mut records = reader.iterator().unwrap();
            assert_eq!(records.next().unwrap().unwrap().getReadName(), Some("r0"));
            assert!(records.next().is_none());
            drop(records);
            reader.close().unwrap();
            drop(reader);
            let expected: Vec<_> = counts.into_iter().map(|n| (capacity, n)).collect();
            assert_eq!(received.into_iter().collect::<Vec<_>>(), expected);
        }
    }
}

#[test]
fn sam_does_not_resume_after_a_physical_end() {
    struct Transient {
        before: Cursor<Vec<u8>>,
        ended: bool,
        after: Cursor<Vec<u8>>,
    }
    impl Read for Transient {
        fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
            if self.ended {
                return self.after.read(dst);
            }
            let n = self.before.read(dst)?;
            self.ended = n == 0 && !dst.is_empty();
            Ok(n)
        }
    }
    // End during detection or after the detection window. A second
    // source read could complete the partial line as a valid BAM1 record.
    for n in [2341, 2] {
        let mut source = Transient {
            before: Cursor::new([blocks("BA"), EMPTY.repeat(n)].concat()),
            ended: false,
            after: Cursor::new(file(RECORD.replace("r0", "M1"))),
        };
        {
            let input = SamInputResource::ofInputStream(&mut source);
            let mut reader = SamReaderFactory::makeDefault().openResource(input).unwrap();
            let mut records = reader.iterator().unwrap();
            let error = records.next().unwrap().expect_err("read through EOF");
            assert!(error.to_string().ends_with("Line: BA"), "{error}");
            assert!(records.next().is_none());
        }
        assert!(source.ended);
        assert_eq!(source.after.position(), 0);
    }
}

#[test]
fn sam_pipe_writer_can_wait_after_each_complete_member() {
    // Fill the ordinary 64 KiB format window with one member. Opening
    // reads the first line and each next() reads one more line ahead.
    let mut first = format!("{HEADER}@CO\t");
    first.push_str(&"x".repeat(STORED_SIZE - first.len() - 1 - RECORD.len()));
    first.push('\n');
    first.push_str(RECORD);
    let members = [
        stored_member(first.as_bytes()),
        blocks(RECORD.replace("r0", "r1")),
        blocks(RECORD.replace("r0", "r2")),
    ];
    let (read, mut write) = io::pipe().unwrap();
    let (ready, wait) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        for member in members {
            write.write_all(&member).unwrap();
            wait.recv_timeout(Duration::from_secs(5))
                .expect("reader waited for another member");
        }
    });
    let input = SamInputResource::ofInputStream(read);
    let mut reader = SamReaderFactory::makeDefault().openResource(input).unwrap();
    let mut records = reader.iterator().unwrap();
    for name in ["r0", "r1", "r2"] {
        ready.send(()).unwrap();
        assert_eq!(records.next().unwrap().unwrap().getReadName(), Some(name));
    }
    assert!(records.next().is_none());
    writer.join().unwrap();
}

#[test]
fn text_mode_does_not_change_java_reads_or_skip_damage() {
    let bytes = [file("a"), file("b")].concat();
    let damaged = [EMPTY, &[0; 18], b"!"].concat();
    macro_rules! check {
        ($stream:ident) => {{
            let mut input = $stream::new(Cursor::new(bytes.clone())).withTextReads();
            let mut buf = [0; 8];
            assert_eq!(input.readRange(&mut buf, 0, 8).unwrap(), 1);
            assert_eq!(buf[0], b'a');
            assert_eq!(input.read().unwrap(), i32::from(b'b'));
            let mut input = $stream::new(Cursor::new(damaged.clone())).withTextReads();
            assert_eq!(
                Read::read(&mut input, &mut buf).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert!(Read::read(&mut input, &mut buf)
                .unwrap_err()
                .to_string()
                .starts_with("Incorrect header size"));
        }};
    }
    check!(BlockCompressedInputStream);
    check!(AsyncBlockCompressedInputStream);
}

#[test]
fn positions_follow_data_empty_members_and_errors_in_both_modes() {
    let data = blocks("ab");
    let empty = (data.len() as i64) << 16;
    let tail = empty + ((EMPTY.len() as i64) << 16);
    let bytes = [&data[..], EMPTY, b"!"].concat();
    macro_rules! check {
        ($stream:ident, $after_error:expr) => {{
            for text in [false, true] {
                let mut input =
                    $stream::fromSeekable(SeekableMemoryStream::new(bytes.clone(), None));
                if text {
                    input = input.withTextReads();
                }
                let position = |s: &$stream, expected| {
                    assert_eq!(s.getFilePointer(), expected);
                    assert_eq!(s.getPosition(), expected);
                };
                position(&input, 0);
                let mut buf = [0; 1];
                assert_eq!(Read::read(&mut input, &mut buf).unwrap(), 1);
                position(&input, 1);
                assert_eq!(Read::read(&mut input, &mut buf).unwrap(), 1);
                position(&input, empty);
                assert_eq!(input.available().unwrap(), 0);
                position(&input, empty);
                assert_eq!(
                    input.seek(empty | 1).unwrap_err().kind(),
                    io::ErrorKind::InvalidInput
                );
                position(&input, empty);
                let err = Read::read(&mut input, &mut buf).unwrap_err();
                assert!(err.to_string().starts_with("Incorrect header size"));
                position(&input, $after_error);
                input.close().unwrap();
                position(&input, 0);
                assert_eq!(Read::read(&mut input, &mut buf).unwrap(), 0);
            }
        }};
    }
    // The worker records the position before the failed load. The
    // synchronous decoder installs the incomplete header at its address.
    check!(BlockCompressedInputStream, tail);
    check!(AsyncBlockCompressedInputStream, empty);
}

#[test]
fn zero_length_reads_leave_the_source_untouched() {
    macro_rules! check {
        ($stream:ident) => {{
            for text in [false, true] {
                let (calls, received) = mpsc::channel();
                let mut input = $stream::new(CountingSource {
                    data: Cursor::new(vec![b'x']),
                    limit: 1,
                    calls,
                });
                if text {
                    input = input.withTextReads();
                }
                assert_eq!(Read::read(&mut input, &mut []).unwrap(), 0);
                input.close().unwrap();
                assert_eq!(received.try_iter().count(), 0);
            }
        }};
    }
    check!(BlockCompressedInputStream);
    check!(AsyncBlockCompressedInputStream);
}

#[test]
fn text_streams_and_sam_accept_one_byte_per_source_read() {
    let bytes = [blocks(HEADER), EMPTY.repeat(3), file(RECORD)].concat();
    let (calls, received) = mpsc::channel();
    let source = || CountingSource {
        data: Cursor::new(bytes.clone()),
        limit: 1,
        calls: calls.clone(),
    };
    assert_eq!(
        sam_names(BlockCompressedInputStream::new(source()).withTextReads()).unwrap(),
        ["r0"]
    );
    assert_eq!(
        sam_names(AsyncBlockCompressedInputStream::new(source()).withTextReads()).unwrap(),
        ["r0"]
    );
    let input = SamInputResource::ofInputStream(source());
    let mut reader = SamReaderFactory::makeDefault().openResource(input).unwrap();
    let mut records = reader.iterator().unwrap();
    assert_eq!(records.next().unwrap().unwrap().getReadName(), Some("r0"));
    assert!(records.next().is_none());
    assert_eq!(
        received.try_iter().filter(|&(_, n)| n == 1).count(),
        3 * bytes.len()
    );
}

#[test]
fn close_and_close_errors_reach_the_caller_in_both_modes() {
    struct Source {
        bytes: Cursor<Vec<u8>>,
        fail: bool,
        closed: mpsc::Sender<()>,
    }
    impl ruhtsjdk::htsjdk::samtools::cram::io::CramInput for Source {
        fn read_bytes(&mut self, buf: &mut [u8]) -> io::Result<i32> {
            let n = self.bytes.read(buf)?;
            Ok(if n == 0 { -1 } else { n as i32 })
        }
        fn close_input(&mut self) -> io::Result<()> {
            self.closed.send(()).unwrap();
            if std::mem::take(&mut self.fail) {
                return Err(io::Error::other("close failed"));
            }
            Ok(())
        }
    }
    macro_rules! check {
        ($stream:ident, $retry:expr) => {{
            for text in [false, true] {
                for fail in [false, true] {
                    for started in [false, true] {
                        let (closed, received) = mpsc::channel();
                        let mut input = $stream::fromCramInput(Source {
                            bytes: Cursor::new([EMPTY, b"!"].concat()),
                            fail,
                            closed,
                        });
                        if text {
                            input = input.withTextReads();
                        }
                        if started {
                            assert_eq!(input.available().unwrap(), 0);
                        }
                        let result = input.close();
                        if fail {
                            assert_eq!(result.unwrap_err().to_string(), "close failed");
                        } else {
                            result.unwrap();
                        }
                        assert_eq!(received.try_iter().count(), 1);
                        if fail && started && $retry {
                            // A failed close must clear the empty-member history too.
                            let err = Read::read(&mut input, &mut [0; 1]).unwrap_err();
                            assert!(err.to_string().starts_with("Incorrect header size"));
                        }
                        input.close().unwrap();
                        assert_eq!(received.try_iter().count(), usize::from(fail && $retry));
                        assert_eq!(Read::read(&mut input, &mut [0; 1]).unwrap(), 0);
                        assert!(input.seek(0).is_err());
                    }
                }
            }
        }};
    }
    // A failed sync close leaves its source open. The async stream
    // relinquishes it even if closing the worker failed.
    check!(BlockCompressedInputStream, true);
    check!(AsyncBlockCompressedInputStream, false);
}

#[test]
fn async_bam_fast_path_and_cross_member_fallback_agree() {
    let (header, record) = bam_parts();
    let mut raw = header;
    for _ in 0..2048 {
        raw.extend_from_slice(&record);
    }
    let mut bytes = file(&raw);
    let second = u16::from_le_bytes([bytes[16], bytes[17]]) as usize + 1;
    assert!(second + EMPTY.len() < bytes.len());
    let read = |data: &[u8], asynchronous| {
        let mut factory = SamReaderFactory::makeDefault();
        factory.setUseAsyncIo(asynchronous);
        let input = SamInputResource::ofOwnedInputStream(Cursor::new(data.to_owned()));
        let mut reader = factory.openResource(input).unwrap();
        assert_eq!(reader.isAsynchronous(), asynchronous);
        let mut output = Vec::new();
        let mut codec = BAMRecordCodec::new(None);
        for row in reader.iterator().unwrap() {
            match row {
                Ok(mut r) => codec.encodeTo(&mut r, &mut output).unwrap(),
                Err(error) => return (output, Some(error.to_string())),
            }
        }
        (output, None)
    };
    let good = read(&bytes, false);
    assert_eq!(good.0, record.repeat(2048));
    assert_eq!(good.1, None);
    assert_eq!(good, read(&bytes, true));
    bytes[second + 18] |= 6;
    let broken = read(&bytes, false);
    assert!(broken.1.is_some() && !broken.0.is_empty());
    assert_eq!(broken, read(&bytes, true));
}

#[test]
fn async_bam_handles_empty_input_and_one_record_split_at_any_byte() {
    let (header, record) = bam_parts();
    let read = |bytes| {
        let mut factory = SamReaderFactory::makeDefault();
        factory.setUseAsyncIo(true);
        let input = SamInputResource::ofOwnedInputStream(Cursor::new(bytes));
        let mut reader = factory.openResource(input).unwrap();
        assert!(reader.isAsynchronous());
        let mut output = Vec::new();
        let mut codec = BAMRecordCodec::new(None);
        for result in reader.iterator().unwrap() {
            codec.encodeTo(&mut result.unwrap(), &mut output).unwrap();
        }
        output
    };
    assert!(read(file(&header)).is_empty());
    for i in 0..=record.len() {
        let first = blocks([header.as_slice(), &record[..i]].concat());
        assert_eq!(
            read([first, file(&record[i..])].concat()),
            record,
            "split {i}"
        );
    }
}
