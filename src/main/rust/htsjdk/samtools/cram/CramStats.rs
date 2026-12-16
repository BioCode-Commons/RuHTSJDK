//! CRAM compression summaries from stored block sizes. Records and
//! external payloads do not need to be decoded to count them.
#![allow(non_snake_case)]
use super::{
    build::CramContainerIterator,
    io::InputStreamUtils,
    structure::{
        block::{Block, BlockCompressionMethod},
        DataSeries,
    },
};
use crate::htsjdk::samtools::seekablestream::SeekableFileStream;
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

#[derive(Default)]
struct Sizes {
    compressed: i64,
    uncompressed: i64,
    methods: BTreeMap<BlockCompressionMethod, i32>,
}
impl Sizes {
    fn add(&mut self, block: &Block) {
        self.compressed = self
            .compressed
            .wrapping_add(i64::from(block.getCompressedContentSize()));
        self.uncompressed = self
            .uncompressed
            .wrapping_add(i64::from(block.getUncompressedContentSize()));
        let entry = self
            .methods
            .entry(block.getCompressionMethod())
            .or_default();
        *entry = entry.wrapping_add(1);
    }
    fn methods(&self) -> String {
        let body = self
            .methods
            .iter()
            .map(|(method, n)| format!("{method}={n}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{{{body}}}")
    }
}
pub(crate) fn grouped(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut result = String::new();
    if value < 0 {
        result.push('-');
    }
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(c);
    }
    result
}
pub(crate) fn ratio(compressed: i64, uncompressed: i64) -> String {
    if uncompressed <= 0 {
        return "0.0".into();
    }
    let number = 100.0 * compressed as f64 / uncompressed as f64;
    // Formatter rounds the decimal representation half up, including at
    // exact 0.05 boundaries where Rust's default formatting rounds to even.
    let text = number.abs().to_string();
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let mut digits = fraction.bytes();
    let first = digits.next().unwrap_or(b'0') - b'0';
    let up = digits.next().is_some_and(|c| c >= b'5');
    let tenths =
        whole.parse::<u128>().expect("finite decimal") * 10 + u128::from(first) + u128::from(up);
    let sign = if number.is_sign_negative() { "-" } else { "" };
    format!("{sign}{}.{}", tenths / 10, tenths % 10)
}

pub struct CramStats;
impl CramStats {
    /// Return the status to the caller instead of exiting the host process.
    pub fn main(args: &[&str]) -> io::Result<i32> {
        Self::run(args, &mut io::stdout().lock(), &mut io::stderr().lock())
    }
    pub fn run(args: &[&str], out: &mut dyn Write, err: &mut dyn Write) -> io::Result<i32> {
        if args.is_empty() {
            writeln!(err, "Usage: CramStats <file.cram> [file2.cram ...]")?;
            return Ok(1);
        }
        for &path in args {
            Self::dumpStats(path, out)?;
            writeln!(out)?;
        }
        Ok(0)
    }
    fn dumpStats(path: &str, out: &mut dyn Write) -> io::Result<()> {
        writeln!(out, "=== {path} ===")?;
        let mut totals = BTreeMap::<i32, Sizes>::new();
        let mut containers = 0i32;
        let mut slices = 0i32;
        let mut records = 0i32;
        let input = InputStreamUtils::fromSeekable(SeekableFileStream::new(path)?);
        let mut iter = CramContainerIterator::new(input)?;
        let version = iter.getCramHeader().expect("open stream").getCRAMVersion();
        writeln!(out, "CRAM version: {version}")?;
        for container in &mut iter {
            let container = container?;
            containers = containers.wrapping_add(1);
            records = records.wrapping_add(container.getContainerHeader().getNumberOfRecords());
            for slice in container.getSlices() {
                slices = slices.wrapping_add(1);
                let blocks = slice.getSliceBlocks();
                totals.entry(-1).or_default().add(blocks.getCoreBlock());
                for id in blocks.getExternalContentIDs() {
                    let block = blocks.getExternalBlock(id).expect("listed content ID");
                    totals.entry(id).or_default().add(block);
                }
            }
        }
        iter.close()?;
        let (compressed, uncompressed) = totals.values().fold((0i64, 0i64), |(c, u), s| {
            (c.wrapping_add(s.compressed), u.wrapping_add(s.uncompressed))
        });
        writeln!(
            out,
            "Containers: {containers}, Slices: {slices}, Records: {}",
            grouped(records.into())
        )?;
        writeln!(
            out,
            "Total: compressed={}  uncompressed={}  ratio={}%\n",
            grouped(compressed),
            grouped(uncompressed),
            ratio(compressed, uncompressed)
        )?;
        writeln!(
            out,
            "{:<6} {:<14} {:>12} {:>12} {:>7}  Methods",
            "ID", "Series", "Compressed", "Uncompressed", "Ratio"
        )?;
        writeln!(out, "{}", "-".repeat(80))?;
        let mut names: BTreeMap<_, _> = DataSeries::values()
            .iter()
            .map(|s| (s.getExternalBlockContentId(), s.getCanonicalName()))
            .collect();
        names.insert(-1, "CORE");
        for (id, s) in totals {
            let name = names
                .get(&id)
                .map_or_else(|| format!("TAG:{id}"), |name| (*name).to_owned());
            writeln!(
                out,
                "{id:<6} {name:<14} {:>12} {:>12} {:>6}%  {}",
                grouped(s.compressed),
                grouped(s.uncompressed),
                ratio(s.compressed, s.uncompressed),
                s.methods()
            )?;
        }
        Ok(())
    }
}
