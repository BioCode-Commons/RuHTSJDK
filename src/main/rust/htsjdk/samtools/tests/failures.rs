//! Class, message and causes of failures that Java's code turns into another exception, or that
//! come from the code of a message.
use super::{
    encoded_records::decode,
    frames::{header, Frame, Style},
};
use crate::htsjdk::samtools::{
    cram::{
        build::CRAMReferenceRegion,
        common::CramVersions,
        compression::{
            fqzcomp::FQZCompDecode,
            nametokenisation::NameTokenisationDecode,
            range::RangeDecode,
            rans::{RANS4x8Decode, RANSNx16Decode},
            BZIP2ExternalCompressor, ExternalCompressor, LZMAExternalCompressor,
        },
        encoding::{
            core::{
                experimental::{GolombIntegerCodec, GolombLongCodec, GolombRiceIntegerCodec},
                huffmanUtils::{HuffmanCanoncialCodeGenerator, HuffmanParams},
                BetaIntegerCodec, CanonicalHuffmanByteCodec, CanonicalHuffmanIntegerCodec,
                GammaIntegerCodec, SubexponentialIntegerCodec,
            },
            external::{
                ByteArrayStopCodec, ExternalByteArrayCodec, ExternalByteCodec,
                ExternalIntegerCodec, ExternalLongCodec,
            },
            CRAMCodec,
        },
        io::{CRAMByteReader, CRAMByteWriter, DefaultBitInputStream, DefaultBitOutputStream},
        r#ref::CRAMLazyReferenceSource,
        structure::{
            block::Block, CRAMCompressionRecord, CRAMConversionError, CRAMEncodingStrategy,
            Container, ContainerHeader, Slice, SubstitutionMatrix, TagKeyCache,
        },
    },
    fastq::BasicFastqWriter,
    fastq::FastqRecord,
    metrics::{
        MetricColumn, MetricHeader, MetricHistogramKey, MetricSchema, MetricsFile, ObjectKey,
    },
    reference::IndexedFastaSequenceFile,
    util::{
        BinaryCodec, BufferedLineReader, FormatType, GzipCodec, HistogramKey, IOUtil, Interval,
        IntervalList, Md5CalculatingOutputStream, RuntimeIOException,
    },
    BAMFileReaderError, BAMIndexError, BAMIndexer, BAMRecordCodec, BAMRecordError, Chunk,
    PairOrientation, SAMFileHeader, SAMFileWriterFactory, SAMRecord, SAMRecordError,
    SAMSequenceRecord, SAMTag, SAMTagCodecError, SAMTagValue, SAMTextHeaderCodec, SAMUtils,
    SamPairUtil, SamReader, SamReaderError, SamReaderFactory, ValidationStringency,
};
use crate::htsjdk::tribble::index::{
    tabix::{TabixFormat, TabixIndex},
    Index,
};
use crate::htsjdk::variant::utils::SAMSequenceDictionaryExtractor;
use crate::{
    testing::Random,
    throwable::{throwable, Throwable},
};
use rustix::fs::{mknodat, symlinkat, FileType, Mode, CWD};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufWriter, Read, Write},
    path::Path,
};

/// Class and message of an error and of its causes.
fn chain(error: &(dyn std::error::Error + 'static)) -> Vec<String> {
    let mut texts = Vec::new();
    let mut next = Some(error);
    while let Some(error) = next {
        texts.push(match throwable(error) {
            Some(known) => format!("{}: {}", known.className(), error),
            None => error.to_string(),
        });
        next = error.source();
    }
    texts
}

#[test]
fn a_failed_write_of_an_interval_list_has_the_class_of_java() {
    let dictionary = header().getSequenceDictionary().clone();
    let contig = dictionary.getSequences()[0]
        .getSequenceName()
        .unwrap()
        .to_owned();
    let mut list = IntervalList::new(SAMFileHeader::withSequenceDictionary(dictionary));
    list.addall((1..20_000).map(|start| Interval::new(contig.as_str(), start, start)))
        .unwrap();
    // The header goes out at once, and its failure is no IOException any more.
    let texts = chain(&list.write("/dev/full").unwrap_err());
    let class = "htsjdk.samtools.util.RuntimeIOException";
    assert_eq!(
        texts[0],
        format!("{class}: java.io.IOException: No space left on device")
    );

    let path = std::env::temp_dir().join(format!("full-{}.interval_list", std::process::id()));
    let mode = Mode::RUSR | Mode::WUSR;
    mknodat(CWD, &path, FileType::Fifo, mode, 0).unwrap();
    let texts = std::thread::scope(|scope| {
        // This reader leaves after the header.
        scope.spawn(|| File::open(&path).unwrap().read_exact(&mut [0; 10]).unwrap());
        chain(&list.write(&path).unwrap_err())
    });
    std::fs::remove_file(&path).unwrap();
    let message = format!(
        "Error writing out interval list to file: {}",
        path.display()
    );
    assert_eq!(texts[0], format!("htsjdk.samtools.SAMException: {message}"));
    assert_eq!(texts[1], "Broken pipe (os error 32)");
}

#[test]
fn a_list_of_files_that_is_a_directory_fails_while_it_is_read() {
    let texts = |name: &str| {
        let error = IOUtil::unrollPaths([name], &[".vcf"]).unwrap_err();
        chain(&error)[0].clone()
    };
    let directory = std::env::temp_dir();
    let class = "java.io.UncheckedIOException";
    assert_eq!(
        texts(directory.to_str().unwrap()),
        format!("{class}: java.io.IOException: Is a directory")
    );
    let missing = directory.join("none/x.list");
    assert_eq!(
        texts(missing.to_str().unwrap()),
        format!(
            "java.lang.IllegalArgumentException: had trouble reading from file://{}",
            missing.display()
        )
    );
}

#[test]
fn a_mapped_record_without_position_or_reference_or_with_text_in_nm_has_no_cram_form() {
    let mut record = SAMRecord::new(Some(header()));
    record.setReadName("r");
    record.setReadBases(b"ACGT".to_vec());
    record.setBaseQualities(vec![30; 4]);
    record.setCigarString("4M");
    record.setAlignmentStart(0);
    let convert = |record: &SAMRecord, reference| {
        let version = &CramVersions::CRAM_v3;
        let strategy = CRAMEncodingStrategy::new();
        let groups = HashMap::new();
        let made =
            CRAMCompressionRecord::fromSAMRecord(version, &strategy, record, reference, 0, &groups);
        match made.err() {
            Some(CRAMConversionError::Record(error)) => chain(&error),
            Some(CRAMConversionError::Thrown(error)) => chain(&error),
            other => panic!("{other:?}"),
        }
    };
    let index = "java.lang.ArrayIndexOutOfBoundsException: Index -1 out of bounds for length 9";
    assert_eq!(convert(&record, Some(&[b'A'; 9])), [index]);
    let null = "java.lang.NullPointerException: \
                Cannot read the array length because \"refBases\" is null";
    assert_eq!(convert(&record, None), [null]);
    record.setAlignmentStart(1);
    record
        .setAttribute(SAMTag::NM, SAMTagValue::String("x".into()))
        .unwrap();
    let cast = "java.lang.ClassCastException: class java.lang.String cannot be cast to class \
                java.lang.Number (java.lang.String and java.lang.Number are in module java.base \
                of loader 'bootstrap')";
    assert_eq!(convert(&record, Some(&[b'A'; 9])), [cast]);
}

#[test]
fn the_uri_of_a_folder_ends_with_a_slash() {
    let name = format!("folder-{}.dict", std::process::id());
    let folder = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let error = SAMSequenceDictionaryExtractor::extractDictionary(&folder).unwrap_err();
    std::fs::remove_dir(&folder).unwrap();
    let start = format!(
        "htsjdk.samtools.SAMException: Cannot figure out type of file file://{}/ from extension.",
        folder.display()
    );
    let texts = chain(&error);
    assert!(texts[0].starts_with(&start), "{texts:?}");
}

#[test]
fn a_codec_that_cannot_write_its_last_bytes_gives_the_reason_of_the_system() {
    let full = BufWriter::new(File::create("/dev/full").unwrap());
    let mut codec = BinaryCodec::fromOutputStream(full);
    codec.writeBytes(b"x").unwrap();
    let texts = chain(&codec.close().unwrap_err());
    let reason = "No space left on device";
    let expected = format!("htsjdk.samtools.util.RuntimeIOException: {reason}");
    assert_eq!(texts[0], expected);
    assert!(texts.last().unwrap().starts_with(reason), "{texts:?}");
}

#[test]
fn a_full_device_is_one_cause_of_a_digest_and_of_a_bam_index() {
    let reason = "No space left on device";
    let class = "htsjdk.samtools.util.RuntimeIOException";
    let last = format!("{reason} (os error 28)");
    let path = std::env::temp_dir().join(format!("full-{}.md5", std::process::id()));
    symlinkat("/dev/full", CWD, &path).unwrap();
    let mut stream = Md5CalculatingOutputStream::new(io::sink(), Some(&path));
    let texts = chain(&stream.close().unwrap_err());
    std::fs::remove_file(&path).unwrap();
    assert_eq!(texts, [format!("{class}: {reason}"), last.clone()]);

    // A BAM file whose first and only block is written when it is closed
    let full = File::create("/dev/full").unwrap();
    let writer = SAMFileWriterFactory::new();
    let header = std::sync::Arc::new(SAMFileHeader::new());
    let mut writer = writer.makeBAMWriterToStream(header, true, full).unwrap();
    let mut texts = chain(&writer.close().unwrap_err());
    texts.dedup();
    assert_eq!(texts, [format!("{class}: {reason}"), last.clone()]);

    let full = BufWriter::new(File::create("/dev/full").unwrap());
    let mut indexer = BAMIndexer::new(full, &SAMFileHeader::new()).unwrap();
    let mut texts = chain(&indexer.finish().unwrap_err());
    // The same exception once more, which is not printed.
    texts.dedup();
    assert_eq!(texts, [format!("{class}: {reason}"), last]);
}

#[test]
fn an_exception_without_a_message_stays_so_in_the_error_of_a_reader() {
    let cut = || io::Error::other(SAMTagCodecError::BufferUnderflow);
    let class = "java.nio.BufferUnderflowException";
    let errors: [Box<dyn Throwable>; 4] = [
        Box::new(BAMRecordError::Io(cut())),
        Box::new(BAMFileReaderError::Io(cut())),
        Box::new(BAMIndexError::Io(cut())),
        Box::new(SamReaderError::Io(cut())),
    ];
    for error in errors {
        assert_eq!((error.className(), error.getMessage()), (class, None));
    }
    // An IOException at the end of a stream is not the exception for the end of a file.
    let checked = || RuntimeIOException::checked(io::ErrorKind::UnexpectedEof, "x".into());
    let class = "htsjdk.samtools.util.RuntimeIOException";
    assert_eq!(BAMRecordError::Io(checked()).className(), class);
    assert_eq!(BAMFileReaderError::Io(checked()).className(), class);
}

#[test]
fn a_missing_fasta_index_is_a_missing_file() {
    let error = IndexedFastaSequenceFile::new("/none/x.fa").err().unwrap();
    let expected = "java.io.FileNotFoundException: /none/x.fa.fai not found.";
    assert_eq!(chain(&error), [expected]);
}

#[test]
fn a_cram_writer_names_the_reason_why_the_reference_is_not_read() {
    let write = |reference: &str| {
        let reference = Some(Path::new(reference));
        let writer = SAMFileWriterFactory::new();
        let error = writer.makeWriter(SAMFileHeader::new(), true, "/none/o.cram", reference);
        let mut texts = chain(&error.err().unwrap());
        texts.dedup();
        texts
    };
    let expected = [
        "htsjdk.samtools.SAMException: Error opening file: /none/x.fa",
        "java.nio.file.NoSuchFileException: /none/x.fa",
    ];
    assert_eq!(write("/none/x.fa"), expected);
    let expected =
        "java.lang.IllegalArgumentException: File is not a supported reference file type: /none/x";
    assert_eq!(write("/none/x"), [expected]);
}

#[test]
fn an_empty_path_is_the_working_directory_and_an_empty_file_is_missing() {
    let directory = std::env::current_dir().unwrap().display().to_string();
    let error = IOUtil::assertFileIsReadable("").unwrap_err().to_string();
    let expected = format!("Cannot read file because it is a directory: file://{directory}");
    assert_eq!(error.trim_end_matches('/'), expected);
    IOUtil::assertDirectoryIsWritable("").unwrap();
    let error = IOUtil::assertDirectoryIsReadable("").unwrap_err();
    let expected = format!("Directory does not exist: {directory}");
    assert_eq!(error.to_string(), expected);
}

#[test]
fn a_lazy_reference_source_refuses_a_whole_sequence_as_a_region() {
    let header = header();
    let expected = "java.lang.IllegalArgumentException: \
        A reference must be supplied that includes the reference sequence for one.";
    let mut source = CRAMLazyReferenceSource::new();
    let mut region = CRAMReferenceRegion::new(&mut source, header.getSequenceDictionary());
    assert_eq!(chain(&region.fetchSequence(0).unwrap_err())[0], expected);
    assert_eq!(
        chain(&region.fetchRegion(0, 0, 9, |_| ()).unwrap_err())[0],
        expected
    );
}

/// Observed with CollectInsertSizeMetrics of Picard, which goes on after such a record.
#[test]
fn the_orientation_of_a_pair_does_not_need_the_name() {
    let mut record = SAMRecord::new(Some(header()));
    record.setReadName("r");
    record.setFlags(0x93);
    record.setReferenceIndex(0).unwrap();
    record.setMateReferenceIndex(0).unwrap();
    record.setAlignmentStart(30);
    record.setMateAlignmentStart(10);
    record.setInferredInsertSize(-24);
    let mut bytes = Vec::new();
    let mut codec = BAMRecordCodec::new(header());
    codec.encodeTo(&mut record, &mut bytes).unwrap();
    // The length of the name.
    bytes[4 + 8] = 0;
    let record = BAMRecordCodec::decode_spill(&mut &bytes[..], &header()).unwrap();
    let mut record = record.unwrap();
    assert!(record.tryGetReadName().is_err());
    let orientation = SamPairUtil::getPairOrientation(&record).unwrap();
    assert_eq!(orientation, PairOrientation::FR);
    record.setReadUnmappedFlag(true);
    let error = SamPairUtil::getPairOrientation(&record).unwrap_err();
    assert_eq!(
        error.className(),
        "java.lang.StringIndexOutOfBoundsException"
    );
}

#[test]
fn the_text_of_a_record_can_fail_in_place_of_the_index() {
    let header = header();
    // An operator that does not exist, behind one that does.
    let mut frame = Random::new(5).frame(Style::Simple);
    (frame.reference, frame.start, frame.flags) = (0, 9, 0);
    frame.cigar = vec![1 << 4, 1 << 4 | 12];
    let record = decode(&frame.bytes(), &header, ValidationStringency::SILENT);
    let record = record.intoReaderRecord().unwrap();
    let failure = record.toString().unwrap_err();
    let mut indexer = BAMIndexer::new(std::io::sink(), &header).unwrap();
    let error = indexer.processAlignment(&record).unwrap_err();
    assert_eq!(chain(&error), chain(&failure));
}

#[test]
fn a_writer_that_cannot_open_its_file_has_the_cause_of_java() {
    let factory = SAMFileWriterFactory::new();
    for (path, context, cause) in [
        ("/none/x.sam", "opening", "NoSuchFileException: /none/x.sam"),
        ("/none/x.bam", "opening", "NoSuchFileException: /none/x.bam"),
        ("/", "opening", "FileSystemException: /: Is a directory"),
        (
            "/none/x.cram",
            "creating CRAM",
            "NoSuchFileException: /none/x.cram",
        ),
    ] {
        let error = factory
            .makeWriter(SAMFileHeader::new(), true, path, None)
            .err()
            .unwrap();
        let error = chain(&error);
        let message = format!("Error {context} file: file://{path}");
        assert_eq!(
            error[0],
            format!("htsjdk.samtools.util.RuntimeIOException: {message}")
        );
        assert_eq!(error.last().unwrap(), &format!("java.nio.file.{cause}"));
    }
}

#[test]
fn an_index_error_without_a_message_has_none() {
    let header = header();
    let failure = |change: &dyn Fn(&mut Frame), operators: Option<u16>| {
        let mut frame = Random::new(5).frame(Style::Simple);
        (frame.reference, frame.start, frame.flags) = (0, 9, 0);
        (frame.cigar, frame.tags) = (vec![10 << 4], Vec::new());
        (frame.bases, frame.length) = (vec![0x11; 5], 10);
        frame.quals = vec![30; 10];
        change(&mut frame);
        let mut bytes = frame.bytes();
        if let Some(operators) = operators {
            bytes[16..18].copy_from_slice(&operators.to_le_bytes());
        }
        let record = decode(&bytes, &header, ValidationStringency::SILENT);
        let record = record.intoReaderRecord().unwrap();
        let mut indexer = BAMIndexer::new(std::io::sink(), &header).unwrap();
        let place = Some(Chunk::new(0, 1 << 16));
        indexer.process_with_chunk(&record, place).unwrap_err()
    };
    // The operators go beyond the end of the record.
    let error = failure(&|_| (), Some(60_000));
    assert_eq!(error.getClassName(), "java.lang.IndexOutOfBoundsException");
    assert_eq!(error.getMessage(), None);
    // The CG tag has three operators and the bytes of one.
    let error = failure(
        &|frame| {
            frame.cigar = vec![10 << 4 | 4, 10 << 4 | 3];
            frame.tags = b"CGBI\x03\0\0\0\xa0\0\0\0".to_vec();
        },
        None,
    );
    assert_eq!(error.getClassName(), "htsjdk.samtools.SAMException");
    let cause = error.getCause().and_then(throwable).unwrap();
    assert_eq!(cause.className(), "java.nio.BufferUnderflowException");
    assert_eq!(cause.getMessage(), None);
}

#[test]
fn half_a_pair_is_printed_as_a_question_mark() {
    let expected = "Invalid fastq character: ?";
    let error = SAMUtils::fastqToPhred("I\u{1d11e}I").unwrap_err();
    assert_eq!(error.getMessage(), expected);
    let record = FastqRecord::new(Some("r"), Some("A"), None, Some("\u{1d11e}"));
    let error = record.getBaseQualities().unwrap_err();
    assert_eq!(error.to_string(), expected);
    // A character of one unit stays.
    let error = SAMUtils::fastqToPhred("\u{e9}").unwrap_err();
    let expected = "Invalid fastq character: \u{e9}";
    assert_eq!(error.getMessage(), expected);
}

/// A stream that fails after its content.
struct Cut(&'static [u8]);
impl Read for Cut {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self.0.read(buffer)? {
            // The error of a decoder, which most readers wrap in a RuntimeIOException.
            0 => Err(RuntimeIOException::checked_of(
                io::ErrorKind::UnexpectedEof,
                "java.io.EOFException",
                Some("cut".into()),
            )),
            n => Ok(n),
        }
    }
}

#[test]
fn a_reader_of_java_does_not_wrap_the_failure_of_its_stream() {
    let cause = "java.io.EOFException: cut";
    let error = IntervalList::fromReader(Cut(b"@HD\tVN:1.6\n")).unwrap_err();
    let expected = [
        "htsjdk.samtools.SAMException: Error parsing interval list.",
        cause,
    ];
    assert_eq!(chain(&error), expected);
    let error = MetricsFile::<i32>::new().read(Cut(b"\n")).unwrap_err();
    let expected = [
        "htsjdk.samtools.SAMException: Could not read metrics from reader.",
        cause,
    ];
    assert_eq!(chain(&error), expected);
}

#[test]
fn a_file_that_cannot_be_opened_is_named_in_the_cause() {
    let missing = "java.nio.file.NoSuchFileException: /none/x";
    let last = |error: &(dyn std::error::Error + 'static)| chain(error).pop().unwrap();
    let error = IOUtil::unrollFiles(["/none/x"], &[".vcf"]).err().unwrap();
    let expected = [
        "java.lang.IllegalArgumentException: had trouble reading from file:///none/x",
        missing,
    ];
    assert_eq!(chain(&error), expected);
    let error = BasicFastqWriter::create("/none/x").err().unwrap();
    assert_eq!(last(&error), missing);
    let error = TabixIndex::new(TabixFormat::VCF, vec![], vec![]);
    let error = error.unwrap().writePath("/none/x").unwrap_err();
    assert_eq!(last(&error), missing);
}

#[test]
fn a_base_that_bam_cannot_store_has_two_exceptions() {
    let header = header();
    let mut record = SAMRecord::new(header.clone());
    record.setReadName("r");
    record.setReadBases(b"A~".to_vec());
    record.setBaseQualities(b"  ".to_vec());
    let error = BAMRecordCodec::new(header).encodeTo(&mut record, std::io::sink());
    let expected = [
        "java.lang.IllegalStateException: Bad base passed to charToCompressedBaseLow: ~(126) in read: r",
        "java.lang.IllegalArgumentException: Bad base passed to charToCompressedBaseLow: ~(126)",
    ];
    let mut texts = chain(&error.unwrap_err());
    texts.dedup();
    assert_eq!(texts, expected);
}

#[test]
fn a_cut_block_header_is_no_end_of_the_file() {
    let path = std::env::temp_dir().join(format!("cut-header-{}.bam", std::process::id()));
    let file = File::create(&path).unwrap();
    let header = std::sync::Arc::new(SAMFileHeader::new());
    let writer = SAMFileWriterFactory::new();
    let mut writer = writer.makeBAMWriterToStream(header, true, file).unwrap();
    writer.close().unwrap();
    drop(writer);
    // No record, and seven bytes behind the empty block of the end
    let mut file = File::options().append(true).open(&path).unwrap();
    file.write_all(b"garbage").unwrap();
    let mut reader = SamReaderFactory::makeDefault().open(&path).unwrap();
    let error = reader.iterator().err().unwrap();
    let class = "htsjdk.samtools.util.RuntimeIOException";
    assert_eq!(error.className(), class);
    let text = format!("Incorrect header size for file: {}", path.display());
    assert_eq!(error.getMessage(), Some(text));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn only_an_io_exception_is_wrapped_while_the_first_record_is_searched() {
    let offset = |path: &Path| {
        let error = SAMUtils::findVirtualOffsetOfFirstRecordInBamPath(path).unwrap_err();
        let mut texts = chain(&error);
        // The typed errors on the way repeat the text of the exception.
        texts.dedup();
        texts
    };
    let class = "htsjdk.samtools.util.RuntimeEOFException";
    let name = format!("first-record-{}.bam", std::process::id());
    let path = std::env::temp_dir().join(name);
    let missing = format!("java.nio.file.NoSuchFileException: {}", path.display());
    let wrapped = format!("{class}: {missing}");
    assert_eq!(offset(&path)[..2], [wrapped, missing]);
    File::create(&path).unwrap();
    let text = "Premature EOF. Expected 4 but only received 0; BinaryCodec in readmode; \
                streamed file (filename not available)";
    let empty = offset(&path);
    std::fs::remove_file(path).unwrap();
    assert_eq!(empty, [format!("{class}: {text}")]);
}

#[test]
fn a_read_error_keeps_the_class_of_an_exception_that_is_not_checked() {
    let class = |error: SAMRecordError| SamReaderError::from(io::Error::other(error)).className();
    let argument = SAMRecordError::IllegalArgument("x".into());
    assert_eq!(class(argument), "java.lang.IllegalArgumentException");
    let index = SAMRecordError::Index("x".into());
    assert_eq!(class(index), "java.lang.ArrayIndexOutOfBoundsException");
    let missing = IOUtil::unopened(Path::new("/none/x"))(io::ErrorKind::NotFound.into());
    let class = SamReaderError::from(missing).className();
    assert_eq!(class, "htsjdk.samtools.util.RuntimeIOException");
}

#[test]
fn a_metric_that_cannot_be_set_names_field_and_value() {
    let read = |kind, value: &str| {
        let schema = MetricSchema::new(
            "p.Metric",
            [("A", kind), ("B", FormatType::Int)].map(|(name, kind)| MetricColumn::new(name, kind)),
        );
        let text = format!("## METRICS CLASS\tp.Metric\nA\tB\n{value}\t1\n");
        let error = MetricsFile::<i32>::withSchema(schema).read(text.as_bytes());
        chain(&error.unwrap_err())
    };
    let outer = "htsjdk.samtools.SAMException: Error setting field A on class of type p.Metric";
    for (kind, value, cause) in [
        (
            FormatType::Long,
            "",
            "Can not set long field p.Metric.A to null value",
        ),
        (
            FormatType::Int,
            "",
            "Can not set int field p.Metric.A to null value",
        ),
        (
            FormatType::Byte,
            "5",
            "Can not set byte field p.Metric.A to java.lang.Integer",
        ),
    ] {
        let cause = format!("java.lang.IllegalArgumentException: {cause}");
        assert_eq!(read(kind, value), [outer, cause.as_str()]);
    }
    let texts = read(FormatType::Iso8601Date, "5 July 2024");
    let class = "htsjdk.samtools.util.DateParser$InvalidDateException: ";
    assert!(texts[0].starts_with(class), "{texts:?}");
}

#[test]
fn a_damaged_metrics_file_fails_with_the_class_of_java() {
    let read = |text: &str| {
        let kinds = [
            ("A", FormatType::Int),
            ("B", FormatType::Double),
            ("C", FormatType::Char),
            ("D", FormatType::Date),
            (
                "E",
                FormatType::Enum {
                    name: "p.Metric$Kind",
                    constants: &["X"],
                },
            ),
            ("F", FormatType::Other("p.Kind")),
        ];
        let columns = kinds.map(|(name, kind)| MetricColumn::new(name, kind));
        let mut file = MetricsFile::<i32>::withSchema(MetricSchema::new("p.Metric", columns));
        file.read(text.as_bytes())
            .map_or_else(|error| chain(&error), |()| Vec::new())
    };
    let header = "## htsjdk.samtools.metrics.StringHeader\n";
    let version = "## htsjdk.samtools.metrics.VersionHeader\n";
    let sam = "htsjdk.samtools.SAMException: ";
    let state = "java.lang.IllegalStateException: ";
    let missing = "java.lang.ClassNotFoundException: ";
    let index = "java.lang.StringIndexOutOfBoundsException: ";
    let number = "java.lang.NumberFormatException: For input string: ";
    let load = format!("{sam}Error load and/or instantiating an instance of ");
    for (text, expected) in [
        (format!("{header}# x\n"), vec![]),
        (
            format!("{header}{header}"),
            vec![format!(
                "{state}Consecutive header class lines encountered."
            )],
        ),
        (
            "# x\n".into(),
            vec![format!("{state}Header class must precede header value:# x")],
        ),
        (
            "## p.None\n".into(),
            vec![format!("{load}p.None"), format!("{missing}p.None")],
        ),
        (
            "## None\n".into(),
            vec![
                format!("{load}None"),
                format!("{index}begin -1, end 4, length 4"),
            ],
        ),
        (
            format!("{version}# x\n"),
            vec![
                "java.lang.ArrayIndexOutOfBoundsException: Index 1 out of bounds for length 1"
                    .into(),
            ],
        ),
        (
            "x\n".into(),
            vec![format!(
                "{sam}Illegal state. Found following string in metrics file header: x"
            )],
        ),
        (
            "## METRICS CLASS\tp.None\n".into(),
            vec![
                format!("{sam}Could not locate class with name p.None"),
                format!("{missing}p.None"),
            ],
        ),
        (
            "## METRICS CLASS\tNone\n".into(),
            vec![format!("{index}begin -1, end 4, length 4")],
        ),
        (
            "## METRICS CLASS\t\u{1F600}\n".into(),
            vec![format!("{index}begin -1, end 2, length 2")],
        ),
        (
            "## METRICS CLASS\tp.Metric\nG\n".into(),
            vec![format!(
                "{sam}Could not get field with name G from class p.Metric"
            )],
        ),
        (
            "## HISTOGRAM\tp.None\n".into(),
            vec![format!("{sam}Could not load class with name p.None")],
        ),
        (
            "## HISTOGRAM\tNone\n".into(),
            vec![format!("{index}begin -1, end 4, length 4")],
        ),
        (
            "## HISTOGRAM\tjava.lang.Integer\nk\tv\nx\t1\n".into(),
            vec![format!("{number}\"x\"")],
        ),
        (
            "## HISTOGRAM\tjava.lang.Integer\nk\tv\n1\tx\n".into(),
            vec![format!("{number}\"x\"")],
        ),
    ] {
        assert_eq!(read(&text), expected, "{text}");
    }
    let argument = "java.lang.IllegalArgumentException: No enum constant p.Metric.Kind.Y";
    let parameter = "java.security.InvalidParameterException: Don't know how to convert a String \
                     to a p.Kind";
    for (column, value, expected) in [
        ("A", "x", vec![format!("{number}\"x\"")]),
        (
            "B",
            " ",
            vec!["java.lang.NumberFormatException: empty String".to_owned()],
        ),
        (
            "C",
            "xy",
            vec![format!(
                "{sam}Cannot parse string into char because length != 1 : xy"
            )],
        ),
        (
            "D",
            "x",
            vec![
                format!("{sam}Could not parse value as date: x"),
                "java.text.ParseException: Unparseable date: \"x\"".into(),
            ],
        ),
        ("E", "Y", vec![argument.into()]),
        ("F", "x", vec![parameter.into()]),
    ] {
        let text = format!("## METRICS CLASS\tp.Metric\n{column}\tA\n{value}\t1\n");
        assert_eq!(read(&text), expected, "{column}");
    }

    // FormatUtil.parseObject returns an Integer for a Byte.
    let bytes = "## HISTOGRAM\tjava.lang.Byte\nk\tv\n1\t2\n";
    let mut file = MetricsFile::<i32>::new();
    file.read(bytes.as_bytes()).unwrap();
    assert_eq!(
        file.getHistogram().unwrap().get(&1).unwrap().getValue(),
        2.0
    );
    let error = MetricsFile::<i64>::new()
        .read(bytes.as_bytes())
        .unwrap_err();
    assert_eq!(
        chain(&error),
        [format!(
            "{sam}Could not load class with name java.lang.Byte"
        )]
    );
}

/// HTSJDK loads the class of the keys before the labels and converts nothing until the first row.
/// The texts were read from it, called with the same files.
#[test]
fn the_class_of_a_histogram_matters_at_its_first_row() {
    let read = |text: &str| {
        let mut file = MetricsFile::<ObjectKey>::new();
        let kind = FormatType::Enum {
            name: "p.Metric$Kind",
            constants: &["X", "Y"],
        };
        let columns = [MetricColumn::new("E", kind)];
        file.registerSchema(MetricSchema::new("p.Metric", columns));
        let error = file.read(text.as_bytes()).err();
        (file, error.map(|e| chain(&e)))
    };
    let parameter =
        "java.security.InvalidParameterException: Don't know how to convert a String to a";
    let argument = "java.lang.IllegalArgumentException:";
    let sam = "htsjdk.samtools.SAMException:";
    for (class, value, expected) in [
        (
            "java.lang.Object",
            "1",
            format!("{parameter} java.lang.Object"),
        ),
        ("p.Metric", "1", format!("{parameter} p.Metric")),
        (
            "old.p.StringHeader",
            "1",
            format!("{parameter} {}", MetricHeader::STRING_CLASS),
        ),
        (
            "java.lang.Enum",
            "1",
            format!("{argument} java.lang.Enum is not an enum class"),
        ),
        (
            "p.Metric$Kind",
            "Z",
            format!("{argument} No enum constant p.Metric.Kind.Z"),
        ),
        (
            "java.util.Date",
            "1",
            format!("{sam} Could not parse value as date: 1"),
        ),
        (
            "java.lang.Integer",
            "x",
            "java.lang.NumberFormatException: For input string: \"x\"".into(),
        ),
    ] {
        let header = format!("## HISTOGRAM\t{class}\n");
        let (file, error) = read(&format!("{header}\n\n"));
        assert_eq!((file.getNumHistograms(), error), (0, None), "{class}");
        let (file, error) = read(&format!("{header}k\tv\n\n"));
        assert_eq!((file.getNumHistograms(), error), (1, None), "{class}");
        assert!(file.getHistogram().unwrap().isEmpty());
        let (_, error) = read(&format!("{header}k\tv\n{value}\t2\n"));
        assert_eq!(error.unwrap()[0], expected, "{class}");
    }
    let (_, error) = read("## HISTOGRAM\tno.such.Class\nk\tv\n\n");
    let expected = format!("{sam} Could not load class with name no.such.Class");
    assert_eq!(error, Some(vec![expected]));

    let histogram = |class: &str, value: &str| {
        let (file, error) = read(&format!("## HISTOGRAM\t{class}\nk\tv\n{value}\t2\n"));
        assert_eq!(error, None, "{class}");
        file.getHistogram().unwrap().clone()
    };
    for (class, value, text) in [
        ("java.lang.Short", "1", "1"),
        ("java.lang.Long", "4294967296", "4294967296"),
        ("java.lang.Float", "1.5", "1.5"),
        ("java.lang.Double", "2", "2.0"),
        ("java.lang.Boolean", "Y", "true"),
        ("java.lang.Character", "a", "a"),
        ("java.lang.String", "1", "1"),
        ("java.io.File", "a//b/", "a/b"),
        ("p.Metric$Kind", "X", "X"),
    ] {
        let own = histogram(class, value);
        let key = own.keySet().next().unwrap();
        assert_eq!((key.keyClass(), &*key.histogramText()), (class, text));
        assert!(own == histogram(class, value));
        assert!(own != histogram("java.lang.Integer", "1"), "{class}");
    }
    assert!(histogram("java.lang.Byte", "1") == histogram("java.lang.Integer", "1"));
}

fn texts(error: &io::Error) -> String {
    let mut next: Option<&(dyn std::error::Error + 'static)> = Some(error);
    let mut texts = Vec::new();
    while let Some(error) = next {
        texts.push(throwable(error).unwrap().toString());
        next = error.source();
    }
    texts.join(" | ")
}

/// The texts were read from HTSJDK, called with the same bytes.
#[test]
fn a_codec_fails_with_the_exception_of_java() {
    let version = &CramVersions::CRAM_v3;
    let mut block = Vec::new();
    let core = Block::createRawCoreDataBlock([1, 2, 3]).unwrap();
    core.write(version, &mut block).unwrap();
    assert_eq!(block, [0, 5, 0, 3, 3, 1, 2, 3, 255, 124, 242, 200]);
    block[11] ^= 1;
    let block = |bytes: &[u8]| Block::read(version, &mut &*bytes).err();
    let gzip = |crcs: bool, data: &[u8]| {
        let mut codec = GzipCodec::new();
        codec.setCheckCrcs(crcs);
        codec.decompress(data).err()
    };
    let header = [31, 139, 8, 0, 0, 0, 0, 0, 0, 255];
    let member = |data: &[u8], crc: u8| [&header[..], data, &[crc, 0, 0, 0, 1, 0, 0, 0]].concat();
    let rans4x8 = |data: &[u8]| RANS4x8Decode::new().uncompress(data).err();
    let names = |data: &[u8]| NameTokenisationDecode::new().uncompress(data, 0).err();
    let read = |length| CRAMByteReader::new([0; 3]).readFully(length).err();
    let bounds = "java.lang.ArrayIndexOutOfBoundsException: Index";
    let argument = "java.lang.IllegalArgumentException:";
    let inflate = "java.lang.IllegalStateException: Error inflating GZIP data | \
                   java.util.zip.DataFormatException:";
    let stored = [1, 2, 0, 253, 255, 65, 66];
    for (error, expected) in [
        (
            block(&[0, 5, 0, 3, 3, 1, 2, 3, 255, 124, 242, 201]),
            "java.lang.RuntimeException: Block CRC32 mismatch, actual: c9f27cff expected: c8f27cff".into(),
        ),
        (gzip(false, &[0; 17]), format!("{argument} Input too small to be a valid GZIP block")),
        (gzip(false, &[0; 18]), format!("{argument} Invalid GZIP header")),
        (gzip(false, &member(&[7, 0], 0)), format!("{inflate} Invalid or corrupt compressed data")),
        (gzip(false, &member(&stored, 0)), format!("{inflate} Output buffer too small for decompressed data")),
        (rans4x8(&[2, 0, 0, 0, 0]), format!("{argument} Unknown rANS order: 2 | {bounds} 2 out of bounds for length 2")),
        (rans4x8(&[0, 0]), format!("{bounds} 2 out of bounds for length 2")),
        (rans4x8(&[0, 0, 0, 0, 0, 255, 255, 255, 255]), "java.lang.NegativeArraySizeException: -1".into()),
        (RANSNx16Decode::new().uncompress(&[0]).err(), format!("{bounds} 1 out of bounds for length 1")),
        (names(&[0; 3]), "java.nio.BufferUnderflowException".into()),
        (
            names(&[10, 0, 0, 0, 1, 0, 0, 0, 0]),
            "java.lang.NullPointerException: Cannot invoke \"java.nio.ByteBuffer.get()\" because the return value of \"htsjdk.samtools.cram.compression.nametokenisation.TokenStreams.getStream(int, int)\" is null".into(),
        ),
        (FQZCompDecode::uncompress(&[]).err(), "java.nio.BufferUnderflowException".into()),
        (
            FQZCompDecode::uncompress(&[1, 4]).err(),
            "htsjdk.samtools.cram.CRAMException: Invalid FQZComp format version number: 4".into(),
        ),
        (RangeDecode::new().uncompress(&[32, 5, 1]).err(), format!("{argument} newLimit > capacity: (5 > 1)")),
        (read(5), "java.lang.IllegalStateException: Attempted to read 5 bytes but only 3 remain".into()),
        (read(-1), "java.lang.NegativeArraySizeException: -1".into()),
    ] {
        let error = error.unwrap();
        assert_eq!(texts(&error), expected);
        // The reader passes the exception on.
        let (class, reader) = (throwable(&error).unwrap().className(), SamReaderError::from(error));
        assert_eq!(reader.className(), class);
    }
    let checked = gzip(true, &member(&[1, 1, 0, 254, 255, 65], 0)).unwrap();
    let expected = "java.lang.IllegalStateException: GZIP CRC32 mismatch: expected 00000000, got ";
    assert!(texts(&checked).starts_with(expected));
}

/// The texts were read from HTSJDK, whose codecs were called in the same way: without a stream, for
/// a value that the codec cannot write, and with a length where the codec reads only single values.
#[test]
fn a_codec_used_in_a_wrong_way_fails_with_the_exception_of_java() {
    fn three<T>(
        none: &mut dyn CRAMCodec<T>,
        with: &mut dyn CRAMCodec<T>,
        value: T,
    ) -> [Option<io::Error>; 3] {
        [
            none.read().err(),
            none.write(value).err(),
            with.readLength(3).err(),
        ]
    }
    let null = |class: &str, call: &str, stream: &str| {
        format!(
            "java.lang.NullPointerException: Cannot invoke \"htsjdk.samtools.cram.io.{class}.{call}\" \
             because \"{stream}\" is null"
        )
    };
    let bits = |read: &str, write: &str, last: &str| {
        [
            null("BitInputStream", read, "this.coreBlockInputStream"),
            null("BitOutputStream", write, "this.coreBlockOutputStream"),
            format!("java.lang.RuntimeException: {last}"),
        ]
    };
    let huffman = || {
        [
            null("BitInputStream", "readBits(int)", "bitInputStream"),
            null("BitOutputStream", "write(int, int)", "bitOutputStream"),
            "java.lang.RuntimeException: read(length) only applicable array codecs".into(),
        ]
    };
    let numbers = || {
        [
            null("CRAMByteReader", "read()", "reader"),
            null("CRAMByteWriter", "write(int)", "writer"),
            "java.lang.RuntimeException: Not implemented.".into(),
        ]
    };
    let plain = "Not implemented.";
    let several = "Multi-value read method not defined.";
    let i = &mut DefaultBitInputStream::new(CRAMByteReader::new(vec![1, 2, 3, 4, 5, 6, 7, 8]));
    let o = &mut DefaultBitOutputStream::new(Vec::new());
    let r = &mut CRAMByteReader::new(vec![1, 2, 3, 4, 5, 6, 7, 8]);
    let w = &mut CRAMByteWriter::new();
    let bytes = &HuffmanParams::new([65i8, 66], [1, 1]);
    let ints = &HuffmanParams::new([65i32, 66], [1, 1]);
    macro_rules! misuse {
        ($codec:ident($($rest:expr),*), $value:expr) => {
            three(
                &mut $codec::new(None, None, $($rest),*),
                &mut $codec::new(Some(i), Some(o), $($rest),*),
                $value,
            )
        };
        (try $codec:ident($($rest:expr),*), $value:expr) => {
            three(
                &mut $codec::new(None, None, $($rest),*).unwrap(),
                &mut $codec::new(Some(i), Some(o), $($rest),*).unwrap(),
                $value,
            )
        };
        (bytes $codec:ident($($rest:expr),*), $value:expr) => {
            three(
                &mut $codec::new(None, None, $($rest),*),
                &mut $codec::new(Some(r), Some(w), $($rest),*),
                $value,
            )
        };
    }
    let write = "write(int, int)";
    let long = "write(boolean, long)";
    for (errors, expected) in [
        (
            misuse!(BetaIntegerCodec(0, 4), 3),
            bits("readBits(int)", write, plain),
        ),
        (
            misuse!(GammaIntegerCodec(0), 3),
            bits("readBit()", "write(long, int)", plain),
        ),
        (
            misuse!(SubexponentialIntegerCodec(0, 2), 3),
            bits("readBit()", long, plain),
        ),
        (misuse!(try CanonicalHuffmanByteCodec(bytes), 65), huffman()),
        (
            misuse!(try CanonicalHuffmanIntegerCodec(ints), 65),
            huffman(),
        ),
        (
            misuse!(try GolombIntegerCodec(0, 3), 3),
            bits("readBit()", long, several),
        ),
        (
            misuse!(try GolombLongCodec(0, 3), 3),
            bits("readBit()", long, several),
        ),
        (
            misuse!(GolombRiceIntegerCodec(0, 2), 3),
            bits("readBit()", "write(boolean)", plain),
        ),
        (
            misuse!(bytes ExternalByteCodec(), 3),
            [
                null("CRAMByteReader", "read()", "this.inputReader"),
                null("CRAMByteWriter", "write(int)", "this.outputWriter"),
                format!("java.lang.RuntimeException: {plain}"),
            ],
        ),
        (misuse!(bytes ExternalIntegerCodec(), 3), numbers()),
        (misuse!(bytes ExternalLongCodec(), 3), numbers()),
        (
            misuse!(bytes ByteArrayStopCodec(9), vec![3]),
            [
                null("CRAMByteReader", "getBuffer()", "this.inputReader"),
                null("CRAMByteWriter", "write(byte[])", "this.outputWriter"),
                format!("java.lang.RuntimeException: {plain}"),
            ],
        ),
    ] {
        assert_eq!(errors.map(|error| texts(&error.unwrap())), expected);
    }

    let empty = "java.lang.RuntimeException: Unable to map huffman code from input stream to a valid symbol";
    let unknown =
        "java.lang.RuntimeException: Attempt to write a symbol (67) that is not in the symbol \
                   alphabet for this huffman encoder (found code word null).";
    let argument = "java.lang.IllegalArgumentException:";
    let array = &mut ExternalByteArrayCodec::new(None, None);
    for (error, expected) in [
        (
            BetaIntegerCodec::new(Some(i), Some(o), 2, 4)
                .write(-3)
                .err(),
            format!("{argument} Value -3 plus offset 2 must be positive"),
        ),
        (
            BetaIntegerCodec::new(Some(i), Some(o), 2, 4)
                .write(14)
                .err(),
            format!("{argument} Value 14 plus offset 2 is greater than or equal to limit 16"),
        ),
        (
            GammaIntegerCodec::new(Some(i), Some(o), 1).write(-1).err(),
            format!(
                "{argument} Gamma codec handles only positive values.  Value -1 + Offset 1 <= 0"
            ),
        ),
        (
            SubexponentialIntegerCodec::new(Some(i), Some(o), 1, 2)
                .write(-2)
                .err(),
            format!("{argument} Value is less then offset: -2"),
        ),
        (
            GolombIntegerCodec::new(Some(i), Some(o), 0, 1).err(),
            format!("{argument} M parameter must be at least 2."),
        ),
        (
            GolombLongCodec::new(Some(i), Some(o), 0, 1).err(),
            format!("{argument} M parameter must be at least 2."),
        ),
        (
            CanonicalHuffmanByteCodec::new(None, None, bytes)
                .unwrap()
                .write(67)
                .err(),
            unknown.into(),
        ),
        (
            CanonicalHuffmanByteCodec::new(Some(i), Some(o), bytes)
                .unwrap()
                .write(67)
                .err(),
            unknown.into(),
        ),
        (
            CanonicalHuffmanIntegerCodec::new(None, None, ints)
                .unwrap()
                .write(67)
                .err(),
            unknown.into(),
        ),
        (
            CanonicalHuffmanIntegerCodec::new(Some(i), Some(o), ints)
                .unwrap()
                .write(67)
                .err(),
            unknown.into(),
        ),
        (
            CanonicalHuffmanByteCodec::new(Some(i), None, &HuffmanParams::new([], []))
                .unwrap()
                .read()
                .err(),
            empty.into(),
        ),
        (
            CanonicalHuffmanIntegerCodec::new(Some(i), None, &HuffmanParams::new([], []))
                .unwrap()
                .read()
                .err(),
            empty.into(),
        ),
        (
            array.read().err(),
            "java.lang.RuntimeException: Cannot read byte array of unknown length.".into(),
        ),
        (
            array.readLength(3).err(),
            null("CRAMByteReader", "readFully(int)", "this.inputReader"),
        ),
        (
            array.write(vec![3]).err(),
            null("CRAMByteWriter", "write(byte[])", "this.outputWriter"),
        ),
    ] {
        assert_eq!(texts(&error.unwrap()), expected);
    }
}

/// The texts were read from HTSJDK, called with streams that are damaged at the same place.
#[test]
fn a_cram_header_of_another_length_fails_with_the_exception_of_java() {
    let read = |version: &_, content: &[u8]| {
        let block = Block::createGZIPFileHeaderBlock(content).unwrap();
        let mut bytes = Vec::new();
        block.write(version, &mut bytes).unwrap();
        let mut file = Vec::new();
        let container = ContainerHeader::makeSAMFileHeaderContainer(bytes.len() as i32);
        container.write(version, &mut file).unwrap();
        file.extend(bytes);
        Container::readSAMFileHeaderContainer(version, &mut file.as_slice(), None)
    };
    let end =
        "htsjdk.samtools.util.RuntimeIOException: java.io.EOFException | java.io.EOFException";
    let negative = "java.lang.NegativeArraySizeException:";
    let with = |length: i32| [&length.to_le_bytes()[..], b"@HD\tVN:1.6\n"].concat();
    for version in [&CramVersions::CRAM_v2_1, &CramVersions::CRAM_v3] {
        for length in [0, 10, 11] {
            read(version, &with(length)).unwrap();
        }
        for (content, expected) in [
            (with(12), end.to_owned()),
            (with(1000), end.to_owned()),
            (
                with(i32::MAX),
                "java.lang.OutOfMemoryError: Requested array size exceeds VM limit".to_owned(),
            ),
            (with(11)[..4].to_vec(), end.to_owned()),
            (with(-2), format!("{negative} -2")),
            // A byte that is missing counts as 255.
            (with(11)[..1].to_vec(), format!("{negative} -245")),
            (Vec::new(), format!("{negative} -1")),
        ] {
            assert_eq!(texts(&read(version, &content).unwrap_err()), expected);
        }
    }
}

#[test]
fn a_damaged_xz_or_bzip2_stream_fails_with_the_exception_of_java() {
    let text: Vec<u8> = (0..5000)
        .map(|i: i32| (i.wrapping_mul(i) >> 3) as u8)
        .collect();
    let xz = LZMAExternalCompressor::new().compress(&text, None).unwrap();
    let bzip2 = BZIP2ExternalCompressor::new()
        .compress(&text, None)
        .unwrap();
    let changed = |data: &[u8], at: usize, value: &[u8]| {
        let mut data = data.to_vec();
        data[at..at + value.len()].copy_from_slice(value);
        data
    };
    let both = |cause: &str| format!("htsjdk.samtools.util.RuntimeIOException: {cause} | {cause}");
    let copy =
        |cause: &str| format!("htsjdk.samtools.SAMException: Exception copying stream | {cause}");
    let options = "org.tukaani.xz.UnsupportedOptionsException:";
    for (data, expected) in [
        (Vec::new(), both("java.io.EOFException")),
        (xz[..11].to_vec(), both("java.io.EOFException")),
        (
            vec![0; 12],
            both("org.tukaani.xz.XZFormatException: Input is not in the XZ format"),
        ),
        (
            changed(&xz, 8, &[xz[8] ^ 1]),
            both("org.tukaani.xz.CorruptedInputException: XZ Stream Header is corrupt"),
        ),
        (
            changed(&xz, 7, &[16, 155, 2, 110, 92]),
            both(&format!(
                "{options} Unsupported options in XZ Stream Header"
            )),
        ),
        (
            changed(&xz, 7, &[2, 211, 115, 215, 175]),
            both(&format!("{options} Unsupported Check ID 2")),
        ),
        (xz[..100].to_vec(), copy("java.io.EOFException")),
    ] {
        let error = LZMAExternalCompressor::new().uncompress(&data).unwrap_err();
        assert_eq!(texts(&error), expected);
    }
    let end = "java.io.IOException: Unexpected end of stream";
    for (data, expected) in [
        (&bzip2[..100], both(end)),
        (&bzip2[..bzip2.len() - 3], copy(end)),
        (&bzip2[..6], both(end)),
        (
            &[0; 12],
            both("java.io.IOException: Stream is not in the BZip2 format"),
        ),
    ] {
        let error = BZIP2ExternalCompressor::new().uncompress(data).unwrap_err();
        assert_eq!(texts(&error), expected);
    }
    // One packed byte for forty symbols.
    let packed = [160, 40, 2, 65, 66, 1, 0];
    let error = RANSNx16Decode::new().uncompress(&packed).unwrap_err();
    assert_eq!(texts(&error), "java.lang.IndexOutOfBoundsException");
}

/// The texts were read from HTSJDK, called with the same values.
#[test]
fn a_cram_record_fails_with_the_exception_of_java() {
    let bounds = "java.lang.ArrayIndexOutOfBoundsException: Index";
    let list = "java.lang.IndexOutOfBoundsException: Index";
    let argument = "java.lang.IllegalArgumentException:";
    let codes = |symbols: &[i32], lengths: &[i32]| {
        HuffmanCanoncialCodeGenerator::new(&HuffmanParams::new(symbols, lengths))
    };
    let read = |lengths: &[i32], bytes: &[u8]| {
        let generator = codes(&[1, 2][..lengths.len()], lengths).unwrap();
        generator.read(&mut DefaultBitInputStream::new(bytes)).err()
    };
    let matrix = SubstitutionMatrix::new([27; 5]).unwrap();
    let mut header = SAMFileHeader::new();
    let contig = SAMSequenceRecord::new("c", 40).unwrap();
    header.addSequence(contig).unwrap();
    let header = std::sync::Arc::new(header);
    let record = |group: i32, normalized: bool| {
        let (qualities, bases) = (Some(vec![1; 4]), Some(b"AAAA".to_vec()));
        let mut record = CRAMCompressionRecord::new(
            0,
            4,
            0,
            Some("r".into()),
            4,
            -1,
            0,
            0,
            0,
            qualities,
            bases,
            None,
            None,
            group,
            0,
            -1,
            0,
            0,
        )
        .unwrap();
        if normalized {
            record.setIsNormalized();
        }
        record.toSAMRecord(header.clone()).err()
    };
    // A mate that lies beyond the slice.
    let mates = |distance| {
        let (paired, downstream) = (1, 4);
        let record = CRAMCompressionRecord::new(
            0,
            paired,
            downstream,
            None,
            4,
            -1,
            0,
            0,
            0,
            Some(vec![1; 4]),
            Some(b"AAAA".to_vec()),
            None,
            None,
            -1,
            0,
            -1,
            0,
            distance,
        );
        Slice::restore_mates(&mut [record.unwrap()], 0).err()
    };
    let mut source = CRAMLazyReferenceSource::new();
    let mut region = CRAMReferenceRegion::new(&mut source, header.getSequenceDictionary());
    for (error, expected) in [
        (
            codes(&[1], &[32]).err(),
            format!("{argument} Huffman codeword of length 32 exceeds the maximum length of 31"),
        ),
        (read(&[1, 2], &[255]), format!("{bounds} 3 out of bounds for length 3")),
        (
            read(&[1, 1], &[]),
            "htsjdk.samtools.util.RuntimeEOFException: End of stream.".into(),
        ),
        (
            read(&[], &[255]),
            "java.lang.RuntimeException: Unable to map huffman code from input stream to a valid symbol".into(),
        ),
        (
            SubstitutionMatrix::new([0; 3]).err(),
            format!("{bounds} 3 out of bounds for length 3"),
        ),
        (
            matrix.base(-1, 0).err(),
            format!("{argument} CRAM: Attempt to generate a substitution code for invalid reference base '\u{ffff}'"),
        ),
        (matrix.base(65, -1).err(), format!("{bounds} -1 out of bounds for length 128")),
        (
            matrix.base(65, 7).err(),
            format!("{argument} CRAM: Attempt to retrieve a substitution base for invalid base 'A'"),
        ),
        (
            TagKeyCache::new(&[[b"AB"]]).err(),
            format!("{bounds} 2 out of bounds for length 2"),
        ),
        (record(2, true), format!("{list} 2 out of bounds for length 0")),
        (record(-2, true), format!("{list} -2 out of bounds for length 0")),
        (mates(5), format!("{list} 6 out of bounds for length 1")),
        (mates(-5), format!("{list} -4 out of bounds for length 1")),
        (
            record(0, false),
            format!("{argument} record must be normalized to convert to SAMRecord"),
        ),
        (
            region.setEmbeddedReferenceBases(vec![0; 4], 3, 0).err(),
            format!("{argument} Reference sequence index 3 not found"),
        ),
        (
            region.fetchRegion(0, 40, 1, |_| ()).err(),
            format!("{argument} Requested start 40 is beyond the sequence length c"),
        ),
    ] {
        assert_eq!(throwable(&error.unwrap()).unwrap().toString(), expected);
    }
}

#[test]
fn a_header_value_that_cannot_be_read_is_the_cause() {
    let failure = |field: &str| {
        let text = format!("@RG\tID:g\tSM:s\t{field}\n");
        let mut codec = SAMTextHeaderCodec::new();
        codec
            .setValidationStringency(ValidationStringency::STRICT)
            .unwrap();
        let mut input = BufferedLineReader::fromString(&text);
        let mut texts = chain(&codec.decode(&mut input, None).unwrap_err());
        texts.dedup(); // SAMHeaderError and the exception in it
        texts.split_off(1)
    };
    assert_eq!(
        failure("DT:x"),
        [
            "htsjdk.samtools.util.DateParser$InvalidDateException: Could not parse as date: x",
            "java.text.ParseException: Unparseable date: \"x\"",
        ]
    );
    assert_eq!(
        failure("PI:x"),
        ["java.lang.NumberFormatException: For input string: \"x\""]
    );
}
