//! Compare records in stream order. A completed comparison returns zero
//! even if it reports mismatches. The native entry point returns the exit
//! code to its caller without terminating the process.
#![allow(non_snake_case)]

use crate::htsjdk::samtools::util::java_trim;
use crate::htsjdk::{
    beta::plugin::HtsVersion,
    samtools::{
        cram::{
            r#ref::{CRAMReferenceSource, ReferenceBases, ReferenceSource},
            structure::CramHeader,
        },
        util::StringUtil,
        CRAMFileReader, FactorySamReader, PrimitiveSamReader, SAMRecord, SAMSequenceRecord,
        SAMTagValue, SamReadIterator, SamReader, SamReaderFactory, ValidationStringency,
    },
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufWriter, Read, Write},
};

type Result<T> = std::result::Result<T, String>;
fn message(e: impl ToString) -> String {
    e.to_string()
}

pub struct CramComparison;
struct Arguments<'a> {
    file1: &'a str,
    file2: &'a str,
    reference: Option<&'a str>,
    output: Option<&'a str>,
    lenient: bool,
    max_diffs: i32,
    ignore: BTreeSet<&'a str>,
}
impl<'a> Arguments<'a> {
    fn parse(args: &[&'a str], err: &mut dyn Write) -> Result<Option<Self>> {
        let value = |i: usize| {
            args.get(i)
                .copied()
                .ok_or_else(|| format!("Index {i} out of bounds for length {}", args.len()))
        };
        let mut config = Self {
            file1: value(0)?,
            file2: value(1)?,
            reference: None,
            output: None,
            lenient: false,
            max_diffs: 10,
            ignore: BTreeSet::new(),
        };
        let mut i = 2;
        while i < args.len() {
            let key = args[i];
            i += 1;
            match key {
                "--reference" | "-r" => config.reference = Some(value(i)?),
                "--output" | "-o" => config.output = Some(value(i)?),
                "--lenient" => {
                    config.lenient = true;
                    continue;
                }
                "--max-diffs" => config.max_diffs = integer(value(i)?)?,
                "--ignore-tags" => {
                    for name in value(i)?.split(',') {
                        config.ignore.insert(java_trim(name));
                    }
                }
                _ => {
                    let _ = writeln!(err, "Unknown option: {key}");
                    return Ok(None);
                }
            }
            i += 1;
        }
        Ok(Some(config))
    }
}
fn integer(text: &str) -> Result<i32> {
    HtsVersion::parseInt(text).ok_or_else(|| format!("For input string: \"{text}\""))
}
fn grouped(n: i64) -> String {
    let digits = n.to_string();
    let mut result = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(c);
    }
    result
}
struct Report<'a> {
    err: &'a mut dyn Write,
    out: Option<BufWriter<File>>,
}
impl Report<'_> {
    fn emit(&mut self, text: &str) {
        let _ = writeln!(self.err, "{text}");
        if let Some(out) = &mut self.out {
            let _ = writeln!(out, "{text}");
        }
    }
}
impl CramComparison {
    pub const USAGE: &'static str = concat!(
        "Usage: CramComparison <file1> <file2> [options]\n\n",
        "Compare two SAM/BAM/CRAM files record by record.\n\n",
        "Options:\n",
        "  --reference <path>    Reference FASTA (required for CRAM)\n",
        "  --output <path>       Write results to file (default: stderr only)\n",
        "  --lenient             Compare only name, flags, position, bases, qualities\n",
        "  --max-diffs <N>       Stop after N mismatches (default: 10)\n",
        "  --ignore-tags <list>  Comma-separated tags to skip (e.g. MD,NM)\n",
        "  --help                Print this help message\n\n",
        "Exit codes: 0 = comparison completed, 2 = error"
    );
    /// Collapse adjacent M, = and X operations using Java's signed int
    /// run length. Other operations are emitted as received.
    pub fn normalizeCigar<'a>(cigar: impl Into<Option<&'a str>>) -> Result<Option<String>> {
        let Some(cigar) = cigar.into() else {
            return Ok(None);
        };
        if cigar.is_empty() || cigar == "*" {
            return Ok(Some(cigar.to_owned()));
        }
        let mut result = String::with_capacity(cigar.len());
        let mut run = 0i32;
        let mut i = 0;
        while i < cigar.len() {
            let mut j = i;
            for c in cigar[i..].chars() {
                if !StringUtil::fromHexDigit(c).is_ok_and(|d| d < 10) {
                    break;
                }
                j += c.len_utf8();
            }
            let len = integer(&cigar[i..j])?;
            let op = cigar[j..].chars().next().ok_or_else(|| {
                format!(
                    "String index out of range: {}",
                    cigar.encode_utf16().count()
                )
            })?;
            if op.len_utf16() != 1 {
                return Err("For input string: \"\"".into());
            }
            if matches!(op, 'M' | '=' | 'X') {
                run = run.wrapping_add(len);
            } else {
                if run > 0 {
                    result.push_str(&run.to_string());
                    result.push('M');
                    run = 0;
                }
                result.push_str(&len.to_string());
                result.push(op);
            }
            i = j + op.len_utf8();
        }
        if run > 0 {
            result.push_str(&run.to_string());
            result.push('M');
        }
        Ok(Some(result))
    }
    fn compareLenient(a: &SAMRecord, b: &SAMRecord) -> Result<Option<String>> {
        if a.getReadName() != b.getReadName() {
            return Ok(Some(format!(
                "readName: {} vs {}",
                a.getReadName().unwrap_or("null"),
                b.getReadName().unwrap_or("null")
            )));
        }
        if a.getFlags() != b.getFlags() {
            return Ok(Some(format!("flags: {} vs {}", a.getFlags(), b.getFlags())));
        }
        if a.getReferenceName() != b.getReferenceName() {
            return Ok(Some(format!(
                "ref: {} vs {}",
                a.getReferenceName(),
                b.getReferenceName()
            )));
        }
        if a.getAlignmentStart() != b.getAlignmentStart() {
            return Ok(Some(format!(
                "start: {} vs {}",
                a.getAlignmentStart(),
                b.getAlignmentStart()
            )));
        }
        let x = a.getAlignmentEnd().map_err(message)?;
        let y = b.getAlignmentEnd().map_err(message)?;
        if x != y {
            return Ok(Some(format!("end: {x} vs {y}")));
        }
        if a.getReadBases() != b.getReadBases() {
            return Ok(Some("bases differ".into()));
        }
        if a.getBaseQualities() != b.getBaseQualities() {
            return Ok(Some("qualities differ".into()));
        }
        Ok(None)
    }
    fn getTagMap(record: &SAMRecord) -> Result<BTreeMap<String, SAMTagValue>> {
        Ok(record
            .getAttributes()
            .map_err(message)?
            .into_iter()
            .map(|tv| (tv.tag, tv.value))
            .collect())
    }
    fn compareStrict(
        a: &SAMRecord,
        b: &SAMRecord,
        ignore: &BTreeSet<&str>,
    ) -> Result<Option<String>> {
        if let Some(diff) = Self::compareLenient(a, b)? {
            return Ok(Some(diff));
        }
        if !a.getReadUnmappedFlag() && a.getMappingQuality() != b.getMappingQuality() {
            return Ok(Some(format!(
                "mapQ: {} vs {}",
                a.getMappingQuality(),
                b.getMappingQuality()
            )));
        }
        let raw_a = a.tryGetCigarString().map_err(message)?;
        let cigar_a = Self::normalizeCigar(raw_a)?;
        let raw_b = b.tryGetCigarString().map_err(message)?;
        if cigar_a != Self::normalizeCigar(raw_b)? {
            return Ok(Some(format!(
                "cigar: {} vs {}",
                raw_a.unwrap_or("null"),
                raw_b.unwrap_or("null")
            )));
        }
        if a.getMateReferenceName() != b.getMateReferenceName() {
            return Ok(Some(format!(
                "mateRef: {} vs {}",
                a.getMateReferenceName(),
                b.getMateReferenceName()
            )));
        }
        if a.getMateAlignmentStart() != b.getMateAlignmentStart() {
            return Ok(Some(format!(
                "mateStart: {} vs {}",
                a.getMateAlignmentStart(),
                b.getMateAlignmentStart()
            )));
        }
        if a.getInferredInsertSize() != b.getInferredInsertSize() {
            return Ok(Some(format!(
                "tlen: {} vs {}",
                a.getInferredInsertSize(),
                b.getInferredInsertSize()
            )));
        }
        let left = Self::getTagMap(a)?;
        let right = Self::getTagMap(b)?;
        let keys: BTreeSet<_> = left.keys().chain(right.keys()).collect();
        for tag in keys {
            if ignore.contains(tag.as_str()) {
                continue;
            }
            let diff = match (left.get(tag), right.get(tag)) {
                (Some(x), Some(y)) if x == y => continue,
                (Some(_), Some(_)) => "values differ",
                _ if matches!(tag.as_str(), "MD" | "NM") => continue,
                (None, _) => "missing in file1, present in file2",
                (_, None) => "present in file1, missing in file2",
            };
            return Ok(Some(format!("tag {tag}: {diff}")));
        }
        Ok(None)
    }
    fn compareFiles(
        config: &Arguments<'_>,
        report: &mut Report<'_>,
        left: &mut dyn CRAMReferenceSource,
        right: &mut dyn CRAMReferenceSource,
    ) -> Result<()> {
        let mut factory = SamReaderFactory::makeDefault();
        factory.setValidationStringency(ValidationStringency::SILENT);
        let mut a = Reader::open(&factory, config.file1, left)?;
        let mut b = Reader::open(&factory, config.file2, right)?;
        let mut one = a.iter()?;
        let mut two = b.iter()?;
        let mut records = 0i64;
        let mut diffs = 0i32;
        while one.hasNext() && two.hasNext() {
            let rec1 = next_record(&mut one)?;
            let rec2 = next_record(&mut two)?;
            records = records.wrapping_add(1);
            let diff = if config.lenient {
                Self::compareLenient(&rec1, &rec2)?
            } else {
                Self::compareStrict(&rec1, &rec2, &config.ignore)?
            };
            if let Some(diff) = diff {
                diffs = diffs.wrapping_add(1);
                if diffs <= config.max_diffs {
                    report.emit(&format!("Record {records}: {diff}"));
                    report.emit(&format!(
                        "  file1: {}",
                        rec1.getSAMString().map_err(message)?
                    ));
                    report.emit(&format!(
                        "  file2: {}",
                        rec2.getSAMString().map_err(message)?
                    ));
                }
            }
        }
        if one.hasNext() || two.hasNext() {
            let mut count1 = records;
            let mut count2 = records;
            while one.hasNext() {
                next_record(&mut one)?;
                count1 = count1.wrapping_add(1);
            }
            while two.hasNext() {
                next_record(&mut two)?;
                count2 = count2.wrapping_add(1);
            }
            report.emit(&format!("FAIL: Record count mismatch: file1 has {count1} records, file2 has {count2} records"));
            return Ok(());
        }
        let n = grouped(records);
        if diffs > 0 {
            let suffix = if diffs > config.max_diffs {
                format!(" (showing first {})", config.max_diffs)
            } else {
                String::new()
            };
            report.emit(&format!("FAIL: {diffs} mismatches in {n} records{suffix}"));
        } else {
            report.emit(&format!("OK: {n} records match"));
        }
        Ok(())
    }
    /// Native form of the library entry point. An invalid option value
    /// returns its Java parse diagnostic, as run lets that exception escape.
    pub fn run(args: &[&str]) -> Result<i32> {
        Self::runWithWriter(args, &mut crate::system_err::SystemErr)
    }
    pub fn runWithWriter(args: &[&str], err: &mut dyn Write) -> Result<i32> {
        let Some(config) = Arguments::parse(args, err)? else {
            return Ok(2);
        };
        let reference: Box<dyn CRAMReferenceSource> = match config.reference {
            Some(path) => Box::new(ReferenceSource::fromPath(path).map_err(message)?),
            None => ReferenceSource::getDefaultCRAMReferenceSource(),
        };
        let reference = RefCell::new(reference);
        let mut left = SharedSource(&reference);
        let mut right = SharedSource(&reference);
        Ok(Self::execute(&config, err, &mut left, &mut right))
    }
    /// Explicit sources take the place of the file-based source named by
    /// --reference, allowing each input to use its own native cache.
    pub fn runWithReferences(
        args: &[&str],
        err: &mut dyn Write,
        left: &mut dyn CRAMReferenceSource,
        right: &mut dyn CRAMReferenceSource,
    ) -> Result<i32> {
        let Some(config) = Arguments::parse(args, err)? else {
            return Ok(2);
        };
        Ok(Self::execute(&config, err, left, right))
    }
    fn execute(
        config: &Arguments<'_>,
        err: &mut dyn Write,
        left: &mut dyn CRAMReferenceSource,
        right: &mut dyn CRAMReferenceSource,
    ) -> i32 {
        let output = match config.output.map(File::create).transpose() {
            Ok(file) => file.map(BufWriter::new),
            Err(e) => {
                let _ = writeln!(err, "ERROR: {e}");
                return 2;
            }
        };
        let mut report = Report { err, out: output };
        match Self::compareFiles(config, &mut report, left, right) {
            Ok(()) => 0,
            Err(e) => {
                let _ = writeln!(report.err, "ERROR: {e}");
                2
            }
        }
    }
    pub fn main(args: &[&str]) -> i32 {
        if args.len() < 2 || args.contains(&"--help") || args.contains(&"-h") {
            println!("{}", Self::USAGE);
            return if args.len() < 2 { 2 } else { 0 };
        }
        Self::run(args).unwrap_or_else(|e| {
            crate::err_println!("ERROR: {e}");
            2
        })
    }
}
fn next_record(it: &mut SamReadIterator<'_>) -> Result<SAMRecord> {
    it.next()
        .ok_or("java.util.NoSuchElementException")?
        .map_err(message)
}
enum Reader<'a> {
    Cram(Box<CRAMFileReader<'a>>),
    Other(FactorySamReader<'static>),
}
impl<'a> Reader<'a> {
    fn open(
        factory: &SamReaderFactory,
        path: &str,
        source: &'a mut dyn CRAMReferenceSource,
    ) -> Result<Self> {
        let mut magic = [0; 4];
        let mut file = File::open(path).map_err(message)?;
        if file.read_exact(&mut magic).is_ok() && magic == CramHeader::MAGIC {
            return Ok(Self::Cram(Box::new(
                CRAMFileReader::withOptions(path, None, source, ValidationStringency::SILENT)
                    .map_err(message)?,
            )));
        }
        factory.open(path).map(Self::Other).map_err(message)
    }
    fn iter(&mut self) -> Result<SamReadIterator<'_>> {
        match self {
            Self::Cram(reader) => PrimitiveSamReader::getIterator(reader.as_mut()),
            Self::Other(reader) => reader.iterator(),
        }
        .map_err(message)
    }
}
impl Drop for Reader<'_> {
    fn drop(&mut self) {
        match self {
            Self::Cram(r) => {
                let _ = r.close();
            }
            Self::Other(r) => {
                let _ = r.close();
            }
        }
    }
}
struct SharedSource<'a>(&'a RefCell<Box<dyn CRAMReferenceSource>>);
impl CRAMReferenceSource for SharedSource<'_> {
    fn regionError(&self, message: String) -> std::io::Error {
        self.0.borrow().regionError(message)
    }
    fn getReferenceSnapshot(
        &mut self,
        record: &SAMSequenceRecord,
    ) -> Result<Option<std::sync::Arc<Vec<u8>>>> {
        self.0.borrow_mut().getReferenceSnapshot(record)
    }
    fn getReferenceBases(
        &mut self,
        record: &SAMSequenceRecord,
        variants: bool,
    ) -> Result<Option<Vec<u8>>> {
        self.0.borrow_mut().getReferenceBases(record, variants)
    }
    fn getReferenceBasesByRegion(
        &mut self,
        record: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<Vec<u8>>> {
        self.0
            .borrow_mut()
            .getReferenceBasesByRegion(record, start, length)
    }
    fn regionBases(
        &mut self,
        record: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<ReferenceBases>> {
        self.0.borrow_mut().regionBases(record, start, length)
    }
}
