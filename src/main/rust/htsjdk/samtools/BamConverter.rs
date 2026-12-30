//! Local BAM converter and read-only benchmark. Retain the original variable
//! block through a non-eager BAM copy, including the source's tag order.
//! Native CLI entry points return the status to the host.
#![allow(non_snake_case)]

use super::{
    cram::{
        copy_header, grouped, io::CRAMByteReader, r#ref::ReferenceSource, ratio,
        structure::CramHeader,
    },
    util::{BlockCompressedStreamConstants, BlockGunzipper, Md5CalculatingOutputStream},
    BAMFileReader, BAMFileWriter, CRAMFileReader, DefaultSAMRecordFactory,
    PrimitiveSamReaderToSamReaderAdapter, SAMFileWriterFactory, SAMRecordCoordinateComparator,
    SAMSortOrderChecker, SamReader, SamReaderFactory, SamStreams, SortOrder, ValidationStringency,
};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::Path,
    sync::Arc,
    time::Instant,
};

type Result<T> = std::result::Result<T, String>;

fn message(e: impl ToString) -> String {
    e.to_string()
}
fn size(path: &str) -> i64 {
    fs::metadata(path).map_or(0, |x| x.len() as i64)
}

struct Job<'a> {
    input: &'a str,
    output: Option<&'a str>,
    eager: bool,
    count: i64,
    err: &'a mut dyn Write,
}
impl Job<'_> {
    fn counted(&mut self) {
        self.count = self.count.wrapping_add(1);
        if self.count % 1_000_000 == 0 {
            let _ = writeln!(self.err, "  ... {} records", grouped(self.count));
        }
    }

    fn convert(&mut self) -> Result<()> {
        let mut prefix = Vec::new();
        File::open(self.input)
            .map_err(message)?
            .take(BlockCompressedStreamConstants::MAX_COMPRESSED_BLOCK_SIZE as u64)
            .read_to_end(&mut prefix)
            .map_err(message)?;
        if SamStreams::isBAMFile(&mut CRAMByteReader::new(&prefix)).map_err(message)? {
            let mut input = BAMFileReader::withOptions(
                self.input,
                None,
                false,
                ValidationStringency::SILENT,
                Arc::new(DefaultSAMRecordFactory::new()),
                BlockGunzipper::getDefaultInflaterFactory(),
            )
            .map_err(message)?;
            let result = self.bam(&mut input);
            let close = input.close().map_err(message);
            return result.and(close);
        }
        if prefix.starts_with(&CramHeader::MAGIC) {
            let mut source = ReferenceSource::getDefaultCRAMReferenceSource();
            let reader = CRAMFileReader::withOptions(
                self.input,
                None,
                source.as_mut(),
                ValidationStringency::SILENT,
            )
            .map_err(message)?;
            self.other(PrimitiveSamReaderToSamReaderAdapter::new(
                reader, self.input,
            ))
        } else {
            let reader = SamReaderFactory::makeDefault()
                .setValidationStringency(ValidationStringency::SILENT)
                .open(self.input)
                .map_err(message)?;
            self.other(reader)
        }
    }

    fn bam(&mut self, input: &mut BAMFileReader<'_>) -> Result<()> {
        let source = input.getFileHeader().ok_or("File reader is closed")?;
        let order = source.getSortOrder();
        let mut checker = SAMSortOrderChecker::new(order);
        let mut previous_position = None;
        let mut digest = None;
        let mut sink = if let Some(path) = self.output {
            let output = Path::new(path);
            let regular = !output.exists() || output.is_file();
            // Use the same outer stream as SAMFileWriterFactory while retaining
            // the BAM-only variable-block copy path below.
            let mut writer = if regular && SAMFileWriterFactory::getDefaultCreateMd5File() {
                let file = File::create(output).map_err(message)?;
                let stream = digest.insert(Md5CalculatingOutputStream::new(
                    BufWriter::new(file),
                    Some(Path::new(&format!("{path}.md5"))),
                ));
                BAMFileWriter::new(stream, Some(output)).map_err(message)?
            } else {
                BAMFileWriter::fromFile(output).map_err(message)?
            };
            writer.setOutputResource(super::sam_file_writer_factory::uri(output));
            writer.setSortOrder(order, true).map_err(message)?;
            writer.setHeader(copy_header(source)?).map_err(message)?;
            if regular
                && SAMFileWriterFactory::getDefaultCreateIndexWhileWriting()
                && order == SortOrder::coordinate
            {
                writer.enableBamIndexConstruction().map_err(message)?;
            }
            Some(writer)
        } else {
            None
        };
        let result: Result<()> = (|| {
            for item in input.getIterator().map_err(message)? {
                let mut record = item.map_err(message)?;
                if self.eager {
                    record.eagerDecode().map_err(message)?;
                }
                if let Some(writer) = sink.as_mut() {
                    record
                        .setHeader(writer.getSharedHeader())
                        .map_err(message)?;
                    // Coordinate checks need only the fixed fields. Other
                    // comparators may request a decoded view without making
                    // the original variable block stale.
                    if !matches!(order, SortOrder::unknown | SortOrder::unsorted) {
                        let view = if order == SortOrder::coordinate {
                            record.encodingFields()
                        } else {
                            record.asSAMRecord().map_err(message)?
                        };
                        // The converter drops this record after writing. Keep only the two
                        // values inspected by coordinate file-order comparison.
                        let sorted = if order == SortOrder::coordinate {
                            let pos = (
                                view.getReferenceIndex().map_err(message)?,
                                view.getAlignmentStart(),
                            );
                            previous_position.replace(pos).is_none_or(|prev| {
                                SAMRecordCoordinateComparator::compare_positions(prev, pos) <= 0
                            })
                        } else {
                            checker.isSorted(view.clone()).map_err(message)?
                        };
                        if !sorted {
                            let key = checker
                                .getSortKey(view)
                                .map_err(message)?
                                .unwrap_or_else(|| "null".into());
                            let file = writer.getFilename().unwrap_or("null");
                            return Err(format!("Alignments added out of order in SAMFileWriterImpl.addAlignment for {file}. Sort order is {order}. Offending records are at [{key}] and [{key}]"));
                        }
                    }
                    writer.write_converted_bam(record).map_err(message)?;
                }
                self.counted();
            }
            Ok(())
        })();
        let close = sink
            .as_mut()
            .map(|w| w.close())
            .transpose()
            .map_err(message);
        // The digest covers the entire compressed stream, including its
        // terminator. Close the writer even if iteration failed.
        drop(sink);
        let close = close.and_then(|_| match digest.as_mut() {
            Some(stream) => stream.close().map_err(message),
            None => Ok(()),
        });
        result.and(close)
    }

    fn other<'r>(&mut self, mut input: impl SamReader<'r>) -> Result<()> {
        let result: Result<()> = (|| {
            let mut sink = if let Some(path) = self.output {
                let header = copy_header(input.getFileHeader().ok_or("File reader is closed")?)?;
                Some(
                    SAMFileWriterFactory::new()
                        .makeBAMWriter(header, true, path)
                        .map_err(message)?,
                )
            } else {
                None
            };
            let rows: Result<()> = (|| {
                for item in input.iterator().map_err(message)? {
                    let record = item.map_err(message)?;
                    if self.eager {
                        record.eagerDecode().map_err(message)?;
                    }
                    if let Some(writer) = sink.as_mut() {
                        writer.addAlignment(record).map_err(message)?;
                    }
                    self.counted();
                }
                Ok(())
            })();
            let close = sink
                .as_mut()
                .map(|w| w.close())
                .transpose()
                .map_err(message);
            rows?;
            close?;
            Ok(())
        })();
        result.and(input.close().map_err(message))
    }
}

pub struct BamConverter;
impl BamConverter {
    pub const USAGE: &'static str = "Usage: BamConverter <input> [output]\n\nRead and optionally convert a BAM file.\n\nArguments:\n  input              Input BAM file\n  output             Optional output BAM file (omit to read-only)";

    pub fn main(args: &[&str]) -> i32 {
        Self::run(args, &mut io::stdout().lock(), &mut io::stderr().lock())
    }
    pub fn run(args: &[&str], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
        if Self::hasFlag(args, "--help") || Self::hasFlag(args, "-h") {
            let _ = writeln!(out, "{}", Self::USAGE);
            return 0;
        }
        let eager = Self::hasFlag(args, "--eager");
        // Double-hyphen flags are ignored when collecting positional paths.
        let mut paths = args.iter().copied().filter(|s| !s.starts_with("--"));
        let Some(input) = paths.next() else {
            let _ = writeln!(err, "{}", Self::USAGE);
            return 1;
        };
        let output = paths.next();
        if let Some(path) = output {
            let suffix = if eager { " (eager decode)" } else { "" };
            let _ = writeln!(err, "Converting {input} -> {path}{suffix}");
        } else {
            let suffix = if eager { ", eager decode" } else { "" };
            let _ = writeln!(err, "Reading {input} (no output{suffix})");
        }
        let mut job = Job {
            input,
            output,
            eager,
            count: 0,
            err,
        };
        let start = Instant::now();
        if let Err(error) = job.convert() {
            return Self::die(err, &format!("Error: {error}"));
        }
        let tenths = (start.elapsed().as_millis() + 50) / 100;
        let input_size = size(input);
        let message = format!(
            "Done. {} records in {}.{}s. Input: {} bytes",
            grouped(job.count),
            tenths / 10,
            tenths % 10,
            grouped(input_size)
        );
        if let Some(path) = output {
            let output_size = size(path);
            let _ = writeln!(
                err,
                "{message}, Output: {} bytes ({}%)",
                grouped(output_size),
                ratio(output_size, input_size)
            );
        } else {
            let _ = writeln!(err, "{message}");
        }
        0
    }

    fn hasFlag(args: &[&str], flag: &str) -> bool {
        args.contains(&flag)
    }

    // Return the exit status to the CLI host so embedded callers can recover.
    fn die(err: &mut dyn Write, message: &str) -> i32 {
        let _ = writeln!(err, "ERROR: {message}");
        let _ = writeln!(err);
        let _ = writeln!(err, "{}", Self::USAGE);
        1
    }
}
