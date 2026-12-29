//! Local SAM, BAM and CRAM conversion, including the read-only mode.
//! The caller receives a process status. Failures use native diagnostics
//! without a JVM stack trace. Counts and sizes use US decimal formatting.
#![allow(non_snake_case)]

use super::{
    cram_stats::{grouped, ratio},
    r#ref::{CRAMReferenceSource, ReferenceSource},
    structure::{CRAMCompressionProfile as Profile, CRAMEncodingStrategy, CramHeader},
};
use crate::htsjdk::samtools::{
    CRAMFileReader, FactorySAMFileWriter, PrimitiveSamReaderToSamReaderAdapter, SAMFileHeader,
    SAMFileWriterFactory, SamReader, SamReaderFactory, ValidationStringency,
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    time::Instant,
};

type Result<T> = std::result::Result<T, String>;

pub struct CramConverter;

struct Options<'a> {
    input: &'a str,
    output: Option<&'a str>,
    reference: Option<&'a Path>,
    profile: Profile,
}

fn message(error: impl ToString) -> String {
    error.to_string()
}

fn size(path: &str) -> i64 {
    fs::metadata(path).map_or(0, |info| info.len() as i64)
}

impl<'a> Options<'a> {
    fn parse(args: &[&'a str]) -> Result<Self> {
        let input = args[0];
        let output = args.get(1).copied().filter(|path| !path.starts_with('-'));
        let mut reference = None;
        let mut profile = "normal";
        let mut remaining = args[1 + usize::from(output.is_some())..].iter().copied();
        while let Some(option) = remaining.next() {
            match option {
                "--reference" | "-r" => {
                    reference = Some(Path::new(
                        remaining
                            .next()
                            .ok_or("--reference requires a path argument")?,
                    ));
                }
                "--profile" | "-p" => {
                    profile = remaining
                        .next()
                        .ok_or("--profile requires a name argument")?;
                }
                _ => return Err(format!("Unknown option: {option}")),
            }
        }
        let profile = Profile::valueOfCaseInsensitive(profile)?;
        if (input.ends_with(".cram") || output.is_some_and(|s| s.ends_with(".cram")))
            && reference.is_none()
        {
            return Err("--reference is required when reading or writing CRAM files".into());
        }
        Ok(Self {
            input,
            output,
            reference,
            profile,
        })
    }

    fn convert(
        &self,
        source: &mut dyn CRAMReferenceSource,
        strategy: CRAMEncodingStrategy,
        err: &mut dyn Write,
    ) -> Result<i64> {
        // Like the Java reader, choose the input codec by magic. The CLI's
        // separate reference requirement is based on the file suffix.
        let mut magic = [0; 4];
        if File::open(self.input)
            .map_err(message)?
            .read_exact(&mut magic)
            .is_ok()
            && magic == CramHeader::MAGIC
        {
            let reader =
                CRAMFileReader::withOptions(self.input, None, source, ValidationStringency::SILENT)
                    .map_err(message)?;
            self.transfer(
                PrimitiveSamReaderToSamReaderAdapter::new(reader, self.input),
                strategy,
                err,
            )
        } else {
            let reader = SamReaderFactory::makeDefault()
                .setValidationStringency(ValidationStringency::SILENT)
                .open(self.input)
                .map_err(message)?;
            self.transfer(reader, strategy, err)
        }
    }

    fn transfer<'r>(
        &self,
        mut input: impl SamReader<'r>,
        strategy: CRAMEncodingStrategy,
        err: &mut dyn Write,
    ) -> Result<i64> {
        let result: Result<i64> = (|| {
            let mut output = match self.output {
                Some(path) => {
                    let header =
                        copy_header(input.getFileHeader().ok_or("File reader is closed")?)?;
                    let mut factory = SAMFileWriterFactory::new();
                    factory.setCRAMEncodingStrategy(strategy).map_err(message)?;
                    let writer = if path.ends_with(".cram") {
                        factory.makeCRAMWriter(header, true, path, self.reference)
                    } else {
                        factory.makeWriter(header, true, path, self.reference)
                    };
                    Some(writer.map_err(message)?)
                }
                None => None,
            };
            let records = transfer_records(&mut input, output.as_mut(), err);
            // Always finalize the writer before closing the reader. Preserve
            // the first exception when iteration and either close both fail.
            let close = output
                .as_mut()
                .map(|w| w.close())
                .transpose()
                .map_err(message);
            let count = records?;
            close?;
            Ok(count)
        })();
        let close = input.close().map_err(message);
        let count = result?;
        close?;
        Ok(count)
    }
}

// The writer owns its header. A Java SAMFileHeader.clone() round trip can
// update the VN tag, which the converter must leave up to the output codec.
pub(crate) fn copy_header(source: &SAMFileHeader) -> Result<SAMFileHeader> {
    let mut header = SAMFileHeader::withSequenceDictionary(source.getSequenceDictionary().clone());
    header.setAttribute(SAMFileHeader::VERSION_TAG, None)?;
    for (key, value) in source.getAttributes() {
        header.setAttribute(key, Some(value))?;
    }
    header.setReadGroups(source.getReadGroups().iter().cloned());
    header.setProgramRecords(source.getProgramRecords().iter().cloned());
    header.setComments(source.getComments());
    header.setValidationErrors(source.getValidationErrors().iter().cloned());
    Ok(header)
}

fn transfer_records<'r>(
    input: &mut impl SamReader<'r>,
    mut output: Option<&mut FactorySAMFileWriter<'_>>,
    err: &mut dyn Write,
) -> Result<i64> {
    let mut count = 0i64;
    for record in input.iterator().map_err(message)? {
        let record = record.map_err(message)?;
        if let Some(writer) = output.as_mut() {
            writer.addAlignment(record).map_err(message)?;
        }
        count = count.wrapping_add(1);
        if count % 1_000_000 == 0 {
            let _ = writeln!(err, "  ... {} records", grouped(count));
        }
    }
    Ok(count)
}

impl CramConverter {
    pub const USAGE: &'static str = r#"Usage: CramConverter <input> [output] [options]

Convert between SAM, BAM, and CRAM formats.
If output is omitted, reads all records without writing (useful for benchmarking).

Arguments:
  input              Input file (.sam, .bam, or .cram)
  output             Output file (.sam, .bam, or .cram) [optional]

Options:
  --reference <path> Reference FASTA (required for CRAM input or output)
  --profile <name>   CRAM compression profile: fast, normal (default), small, archive
  --help             Print this help message

Examples:
  # Convert BAM to CRAM 3.1 with default (normal) profile:
  CramConverter input.bam output.cram --reference ref.fasta

  # Read-only benchmark (no output):
  CramConverter input.cram --reference ref.fasta

  # Convert CRAM to CRAM with archive profile:
  CramConverter input.cram output.cram --reference ref.fasta --profile archive

  # Convert CRAM to BAM:
  CramConverter input.cram output.bam --reference ref.fasta

  # Convert BAM to CRAM with fast profile (writes CRAM 3.0):
  CramConverter input.bam output.cram --reference ref.fasta --profile fast"#;
    fn die(err: &mut dyn Write, message: &str) -> i32 {
        let _ = writeln!(err, "ERROR: {message}\n\n{}", Self::USAGE);
        1
    }

    pub fn main(args: &[&str]) -> i32 {
        Self::run(
            args,
            &mut io::stdout().lock(),
            &mut crate::system_err::SystemErr,
        )
        .unwrap_or_else(|error| {
            crate::err_println!("{error}");
            1
        })
    }

    /// Return the status that main would pass to System.exit. A failure
    /// setting up the FASTA before opening the input propagates to the caller,
    /// as the Java converter creates the source outside its catch block.
    pub fn run(args: &[&str], out: &mut dyn Write, err: &mut dyn Write) -> Result<i32> {
        if args.contains(&"--help") || args.contains(&"-h") {
            let _ = writeln!(out, "{}", Self::USAGE);
            return Ok(0);
        }
        if args.is_empty() {
            let _ = writeln!(err, "{}", Self::USAGE);
            return Ok(1);
        }
        let options = match Options::parse(args) {
            Ok(options) => options,
            Err(e) => return Ok(Self::die(err, &e)),
        };
        let strategy = options.profile.toStrategy();
        let input = options.input;
        if let Some(output) = options.output {
            let _ = writeln!(
                err,
                "Converting {input} -> {output} (profile={}, version={})",
                options.profile.name().to_ascii_lowercase(),
                strategy.getCramVersion()
            );
        } else {
            let _ = writeln!(err, "Reading {input} (no output)");
        }
        let mut source: Box<dyn CRAMReferenceSource> = match options.reference {
            Some(path) => Box::new(ReferenceSource::fromPath(path).map_err(message)?),
            None => ReferenceSource::getDefaultCRAMReferenceSource(),
        };
        let start = Instant::now();
        let records = match options.convert(source.as_mut(), strategy, err) {
            Ok(count) => grouped(count),
            Err(e) => return Ok(Self::die(err, &format!("Error: {e}"))),
        };
        let tenths = (start.elapsed().as_millis() + 50) / 100;
        let seconds = format!("{}.{}", tenths / 10, tenths % 10);
        let input_size = size(input);
        let message = format!(
            "Done. {records} records in {seconds}s. Input: {} bytes",
            grouped(input_size)
        );
        if let Some(output) = options.output {
            let output_size = size(output);
            let _ = writeln!(
                err,
                "{message}, Output: {} bytes ({}%)",
                grouped(output_size),
                ratio(output_size, input_size)
            );
        } else {
            let _ = writeln!(err, "{message}");
        }
        Ok(0)
    }
}
