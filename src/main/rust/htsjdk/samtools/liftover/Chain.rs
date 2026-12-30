/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! A UCSC chain and its aligned blocks. File coordinates are zero-based
//! and half-open. The indexed Interval is one-based and inclusive.
#![allow(non_snake_case)]
use super::super::util::{
    BufferedLineReader, FormatUtil, IOUtil, IOUtilError, Interval, OverlapDetector, TupleElement,
};
use std::{
    fmt,
    hash::{Hash, Hasher},
    io::{self, Read, Write},
    path::Path,
    sync::Arc,
};

#[derive(Debug)]
pub struct ChainError {
    class: &'static str,
    message: String,
    cause: Option<Box<dyn std::error::Error + Send + Sync>>,
}
impl ChainError {
    fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
            cause: None,
        }
    }
    pub(super) fn sam(message: impl Into<String>) -> Self {
        Self::new("htsjdk.samtools.SAMException", message)
    }
    pub(super) fn argument(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalArgumentException", message)
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> &str {
        &self.message
    }
}
impl fmt::Display for ChainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ChainError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_deref().map(|e| e as &dyn std::error::Error)
    }
}
impl From<IOUtilError> for ChainError {
    fn from(e: IOUtilError) -> Self {
        Self {
            class: e.className(),
            message: e.to_string(),
            cause: Some(Box::new(e)),
        }
    }
}
impl From<io::Error> for ChainError {
    fn from(e: io::Error) -> Self {
        Self {
            class: "htsjdk.samtools.util.RuntimeIOException",
            message: e.to_string(),
            cause: Some(Box::new(e)),
        }
    }
}
type Result<T> = std::result::Result<T, ChainError>;

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct ContinuousBlock {
    pub fromStart: i32,
    pub toStart: i32,
    pub blockLength: i32,
}
impl ContinuousBlock {
    pub fn getFromEnd(&self) -> i32 {
        self.fromStart.wrapping_add(self.blockLength)
    }
    pub fn getToEnd(&self) -> i32 {
        self.toStart.wrapping_add(self.blockLength)
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        combine(combine(self.fromStart, self.toStart), self.blockLength)
    }
}

#[derive(Clone, Debug)]
pub struct Chain {
    pub score: f64,
    pub interval: Interval,
    pub fromSequenceName: String,
    pub fromSequenceSize: i32,
    pub fromChainStart: i32,
    pub fromChainEnd: i32,
    pub toSequenceName: String,
    pub toSequenceSize: i32,
    pub toOppositeStrand: bool,
    pub toChainStart: i32,
    pub toChainEnd: i32,
    pub id: i32,
    blocks: Vec<ContinuousBlock>,
    block_hash: i32,
    pub(super) ordinal: usize,
    pub(super) sorted_blocks: bool,
}
fn combine(hash: i32, number: i32) -> i32 {
    hash.wrapping_mul(31).wrapping_add(number)
}
fn double_bits(value: f64) -> u64 {
    if value.is_nan() {
        f64::NAN.to_bits()
    } else {
        value.to_bits()
    }
}
impl PartialEq for Chain {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.fromChainEnd == other.fromChainEnd
            && self.fromChainStart == other.fromChainStart
            && self.fromSequenceSize == other.fromSequenceSize
            && double_bits(self.score) == double_bits(other.score)
            && self.toChainEnd == other.toChainEnd
            && self.toChainStart == other.toChainStart
            && self.toOppositeStrand == other.toOppositeStrand
            && self.toSequenceSize == other.toSequenceSize
            && self.fromSequenceName == other.fromSequenceName
            && self.toSequenceName == other.toSequenceName
            && self.interval == other.interval
            && self.blocks == other.blocks
    }
}
impl Eq for Chain {}
impl Hash for Chain {
    fn hash<H: Hasher>(&self, h: &mut H) {
        h.write_i32(self.hashCode())
    }
}
impl Chain {
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        let bits = if self.score == 0.0 {
            0
        } else {
            double_bits(self.score)
        };
        let initial = (bits ^ (bits >> 32)) as i32;
        [
            self.interval.hashCode().unwrap_or(0),
            self.fromSequenceName.javaHashCode(),
            self.fromSequenceSize,
            self.fromChainStart,
            self.fromChainEnd,
            self.toSequenceName.javaHashCode(),
            self.toSequenceSize,
            i32::from(self.toOppositeStrand),
            self.toChainStart,
            self.toChainEnd,
            self.id,
            self.block_hash,
        ]
        .into_iter()
        .fold(initial, combine)
    }
    pub fn getBlock(&self, i: i32) -> Result<&ContinuousBlock> {
        self.blocks.get(i as usize).ok_or_else(|| {
            ChainError::new(
                "java.lang.IndexOutOfBoundsException",
                format!("Index {i} out of bounds for length {}", self.blocks.len()),
            )
        })
    }
    pub fn getBlocks(&self) -> &[ContinuousBlock] {
        &self.blocks
    }
    /// Tab-separated output with a terminal block, one empty separator
    /// line, and the six decimal places used by the Java formatter.
    pub fn write(&self, mut writer: impl Write) -> io::Result<()> {
        writeln!(
            writer,
            "chain\t{}\t{}\t{}\t+\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            score_text(self.score),
            self.fromSequenceName,
            self.fromSequenceSize,
            self.fromChainStart,
            self.fromChainEnd,
            self.toSequenceName,
            self.toSequenceSize,
            if self.toOppositeStrand { "-" } else { "+" },
            self.toChainStart,
            self.toChainEnd,
            self.id
        )?;
        for pair in self.blocks.windows(2) {
            let current = pair[0];
            let next = pair[1];
            writeln!(
                writer,
                "{}\t{}\t{}",
                current.blockLength,
                next.fromStart.wrapping_sub(current.getFromEnd()),
                next.toStart.wrapping_sub(current.getToEnd())
            )?;
        }
        let last = self
            .blocks
            .last()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Empty chain"))?;
        writeln!(writer, "{}\n", last.blockLength)
    }
    fn addBlock(&mut self, from: i32, to: i32, size: i32) {
        let value = ContinuousBlock {
            fromStart: from,
            toStart: to,
            blockLength: size,
        };
        self.sorted_blocks &= size > 0 && value.getFromEnd() > from;
        self.block_hash = combine(self.block_hash, value.hashCode());
        self.blocks.push(value);
    }
    fn validatePositive(&self, name: &str, value: i32) -> Result<()> {
        if value <= 0 {
            return Err(ChainError::sam(format!(
                "{name} is not positive: {value} for chain {}",
                self.id
            )));
        }
        Ok(())
    }
    fn validateNonNegative(&self, name: &str, value: i32) -> Result<()> {
        if value < 0 {
            return Err(ChainError::sam(format!(
                "{name} is negative: {value} for chain {}",
                self.id
            )));
        }
        Ok(())
    }
    fn throwChainFileParseException(reason: &str, source: &str, line: i32) -> ChainError {
        ChainError::sam(format!("{reason} in chain file {source} at line {line}"))
    }
    pub fn validate(&self) -> Result<()> {
        let id = self.id;
        self.validatePositive("fromSequenceSize", self.fromSequenceSize)?;
        self.validateNonNegative("fromChainStart", self.fromChainStart)?;
        self.validateNonNegative("fromChainEnd", self.fromChainEnd)?;
        self.validatePositive("toSequenceSize", self.toSequenceSize)?;
        self.validateNonNegative("toChainStart", self.toChainStart)?;
        self.validateNonNegative("toChainEnd", self.toChainEnd)?;
        let from_length = self.fromChainEnd.wrapping_sub(self.fromChainStart);
        self.validatePositive("from length", from_length)?;
        let to_length = self.toChainEnd.wrapping_sub(self.toChainStart);
        self.validatePositive("to length", to_length)?;
        for (side, length, size) in [
            ("From", from_length, self.fromSequenceSize),
            ("To", to_length, self.toSequenceSize),
        ] {
            if length > size {
                return Err(ChainError::sam(format!(
                    "{side} chain length ({length}) < {} sequence length ({size}) for chain {id}",
                    side.to_ascii_lowercase()
                )));
            }
        }
        if self.fromSequenceName.is_empty() {
            return Err(ChainError::sam(format!(
                "Chain {id}has empty from sequence name."
            )));
        }
        if self.toSequenceName.is_empty() {
            return Err(ChainError::sam(format!(
                "Chain {id}has empty to sequence name."
            )));
        }
        let Some((first, last)) = self.blocks.first().zip(self.blocks.last()) else {
            return Err(ChainError::sam(format!("Chain {id} has empty block list.")));
        };
        for (bad, reason) in [
            (
                first.fromStart != self.fromChainStart,
                "First block from start != chain from start",
            ),
            (
                first.toStart != self.toChainStart,
                "First block to start != chain to start",
            ),
            (
                last.getFromEnd() != self.fromChainEnd,
                "Last block from end != chain from end",
            ),
            (
                last.getToEnd() != self.toChainEnd,
                "Last block to end < chain to end",
            ),
        ] {
            if bad {
                return Err(ChainError::sam(format!("{reason} for chain {id}")));
            }
        }
        for (n, pair) in self.blocks.windows(2).enumerate() {
            let i = n + 1;
            for (bad, side) in [
                (pair[1].fromStart < pair[0].getFromEnd(), "from"),
                (pair[1].toStart < pair[0].getToEnd(), "to"),
            ] {
                if bad {
                    return Err(ChainError::sam(format!("Continuous block {i} {side} starts before previous block ends for chain {id}")));
                }
            }
        }
        Ok(())
    }
    pub fn loadChains(path: impl AsRef<Path>) -> Result<OverlapDetector<Arc<Self>>> {
        let path = path.as_ref();
        IOUtil::assertFileIsReadable(path)?;
        let mut reader = BufferedLineReader::new(IOUtil::openFileForReading(path)?);
        Self::loadChainsFromReader(&mut reader, &path.to_string_lossy())
    }
    pub fn loadChainsFromReader<R: Read>(
        reader: &mut BufferedLineReader<R>,
        sourceName: &str,
    ) -> Result<OverlapDetector<Arc<Self>>> {
        let mut detector = OverlapDetector::new(0, 0);
        let mut ordinal = 0;
        while let Some(value) = Self::loadChain(reader, sourceName, ordinal)? {
            let chain = Arc::new(value);
            detector
                .addLhs(chain.clone(), &chain.interval)
                .map_err(ChainError::argument)?;
            ordinal += 1;
        }
        Ok(detector)
    }
    fn loadChain<R: Read>(
        reader: &mut BufferedLineReader<R>,
        source: &str,
        ordinal: usize,
    ) -> Result<Option<Self>> {
        let header = loop {
            let Some(line) = reader.readLine()? else {
                return Ok(None);
            };
            if !line.starts_with('#') {
                break line;
            }
        };
        let fields = split_fields(&header);
        let number = reader.getLineNumber();
        let err = |s: &str| Self::throwChainFileParseException(s, source, number);
        if fields.len() != 13 {
            return Err(err("chain line has wrong number of fields"));
        }
        if fields[0] != "chain" {
            return Err(err("chain line does not start with 'chain'"));
        }
        let format = FormatUtil::new();
        let parse = |index: usize| {
            format
                .parseInt(fields[index])
                .map_err(|_| err("Invalid field"))
        };
        if matches!(fields[1], "?" | "-?") {
            return Err(err("Invalid field"));
        }
        let score = format
            .parseDouble(fields[1])
            .map_err(|_| err("Invalid field"))?;
        let from_size = parse(3)?;
        let from_start = parse(5)?;
        let from_end = parse(6)?;
        let to_size = parse(8)?;
        let to_start = parse(10)?;
        let to_end = parse(11)?;
        let id = parse(12)?;
        let mut chain = Self {
            score,
            interval: Interval::new(fields[2], from_start.wrapping_add(1), from_end),
            fromSequenceName: fields[2].into(),
            fromSequenceSize: from_size,
            fromChainStart: from_start,
            fromChainEnd: from_end,
            toSequenceName: fields[7].into(),
            toSequenceSize: to_size,
            toOppositeStrand: fields[9] == "-",
            toChainStart: to_start,
            toChainEnd: to_end,
            id,
            blocks: Vec::new(),
            block_hash: 1,
            ordinal,
            sorted_blocks: true,
        };
        let (mut from, mut to) = (from_start, to_start);
        let mut terminal = false;
        loop {
            let line = reader.readLine()?;
            let line_number = reader.getLineNumber();
            let fail = |s: &str| Self::throwChainFileParseException(s, source, line_number);
            let Some(line) = line.filter(|s| !s.is_empty()) else {
                if !terminal {
                    return Err(fail("Reached end of chain without seeing terminal block"));
                }
                break;
            };
            if terminal {
                return Err(fail("Terminal block seen before end of chain"));
            }
            let block = split_fields(&line);
            terminal = match block.len() {
                1 => true,
                3 => false,
                _ => return Err(fail("Block line has unexpected number of fields")),
            };
            let number = |field: &str| {
                format
                    .parseInt(field)
                    .map_err(|e| ChainError::new("java.lang.NumberFormatException", e))
            };
            let size = number(block[0])?;
            chain.addBlock(from, to, size);
            if !terminal {
                from = from.wrapping_add(size).wrapping_add(number(block[1])?);
                to = to.wrapping_add(size).wrapping_add(number(block[2])?);
            }
        }
        chain.validate()?;
        Ok(Some(chain))
    }
}

// Pattern.split("\\s") splits on each individual ASCII whitespace character
// and discards trailing empty fields. Repeated internal spaces are meaningful.
fn split_fields(line: &str) -> Vec<&str> {
    let separator = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n' | '\u{000b}' | '\u{000c}');
    let text = line.trim_end_matches(separator);
    if text.is_empty() {
        Vec::new()
    } else {
        text.split(separator).collect()
    }
}
fn score_text(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return (if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        })
        .into();
    }
    // Decimal half-up rounding, including a carry into the integer part.
    // The JDK 17 formatter can select different significant digits from
    // Rust for large scores. Use the same decimal conversion as FormatUtil
    // before padding the fixed-width fraction required by Chain.write.
    let raw = if value.abs() >= (1_u64 << 33) as f64 {
        FormatUtil::new().formatDouble(value.abs())
    } else {
        value.abs().to_string()
    };
    let (integer, fraction) = raw.split_once('.').unwrap_or((&raw, ""));
    let mut digits = integer.as_bytes().to_vec();
    let keep = fraction.len().min(6);
    digits.extend_from_slice(&fraction.as_bytes()[..keep]);
    digits.resize(integer.len() + 6, b'0');
    if fraction.as_bytes().get(6).is_some_and(|n| *n >= b'5') {
        let mut carry = true;
        for digit in digits.iter_mut().rev() {
            if *digit < b'9' {
                *digit += 1;
                carry = false;
                break;
            }
            *digit = b'0';
        }
        if carry {
            digits.insert(0, b'1');
        }
    }
    digits.insert(digits.len() - 6, b'.');
    if value.is_sign_negative() {
        digits.insert(0, b'-');
    }
    String::from_utf8(digits).expect("Decimal digits are ASCII")
}
