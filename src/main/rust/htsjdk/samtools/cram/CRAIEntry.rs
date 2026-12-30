//! One six-column CRAM index row. The text constructor, unlike the numeric
//! constructor, accepts a multiple-reference sentinel in existing indexes.
#![allow(non_snake_case)]
use super::{r#ref::ReferenceContext, CRAMException};
use crate::htsjdk::{beta::plugin::HtsVersion, samtools::util::StringUtil};
use std::{
    fmt,
    io::{self, Write},
    str::FromStr,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct CRAIEntry {
    sequence: i32,
    start: i32,
    span: i32,
    container: i64,
    slice: i32,
    size: i32,
}

fn invalid_number(text: &str) -> CRAMException {
    let message = format!("For input string: \"{text}\"");
    CRAMException::withMessageAndCause(
        format!("java.lang.NumberFormatException: {message}"),
        io::Error::new(io::ErrorKind::InvalidData, message),
    )
}

fn parse_long(s: &str) -> Option<i64> {
    if s.is_ascii() {
        return s.parse().ok();
    }
    let mut digits = String::with_capacity(s.len());
    for (index, c) in s.chars().enumerate() {
        if index == 0 && matches!(c, '+' | '-') {
            digits.push(c);
            continue;
        }
        let d = StringUtil::fromHexDigit(c).ok()?;
        if d > 9 {
            return None;
        }
        digits.push(char::from(b'0' + d));
    }
    digits.parse().ok()
}

impl CRAIEntry {
    pub fn new(
        sequence: i32,
        start: i32,
        span: i32,
        container: i64,
        slice: i32,
        size: i32,
    ) -> Result<Self, CRAMException> {
        if sequence == ReferenceContext::MULTIPLE_REFERENCE_ID {
            return Err(CRAMException::withMessage(
                "Cannot directly index a multiref slice.  Index by its constituent references instead."));
        }
        Ok(Self {
            sequence,
            start,
            span,
            container,
            slice,
            size,
        })
    }
    pub fn fromString(line: &str) -> Result<Self, CRAMException> {
        // String.split with no limit drops trailing empty fields. The empty
        // input is a single field, while a nonempty tab-only input has none.
        let trimmed = line.trim_end_matches('\t');
        let mut fields = [""; 6];
        let mut count = 0;
        if line.is_empty() || !trimmed.is_empty() {
            for token in trimmed.split('\t') {
                if count < fields.len() {
                    fields[count] = token;
                }
                count += 1;
            }
        }
        if count != fields.len() {
            return Err(CRAMException::withMessage(format!(
                "Malformed CRAI index entry: expecting 6 columns but got {count}"
            )));
        }
        let int = |s: &str| HtsVersion::parseInt(s).ok_or_else(|| invalid_number(s));
        Ok(Self {
            sequence: int(fields[0])?,
            start: int(fields[1])?,
            span: int(fields[2])?,
            container: parse_long(fields[3]).ok_or_else(|| invalid_number(fields[3]))?,
            slice: int(fields[4])?,
            size: int(fields[5])?,
        })
    }
    // Five signed i32 values, one signed i64 and five tabs need at most
    // 5 * 11 + 20 + 5 bytes. Fill from the end to avoid per-entry allocations.
    fn serializeToString<'a>(&self, buffer: &'a mut [u8; 80]) -> &'a [u8] {
        let mut start = buffer.len();
        for field in [
            i64::from(self.size),
            i64::from(self.slice),
            self.container,
            i64::from(self.span),
            i64::from(self.start),
            i64::from(self.sequence),
        ] {
            if start < buffer.len() {
                start -= 1;
                buffer[start] = b'\t';
            }
            let mut magnitude = field.unsigned_abs();
            loop {
                start -= 1;
                buffer[start] = b'0' + (magnitude % 10) as u8;
                magnitude /= 10;
                if magnitude == 0 {
                    break;
                }
            }
            if field < 0 {
                start -= 1;
                buffer[start] = b'-';
            }
        }
        &buffer[start..]
    }
    pub fn writeToStream(&self, out: &mut (impl Write + ?Sized)) -> io::Result<()> {
        out.write_all(self.serializeToString(&mut [0; 80]))?;
        out.write_all(b"\n")
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
    /// The Java ordering deliberately ignores span and size, unlike equals.
    pub fn compareTo(&self, other: &Self) -> i32 {
        let key = |entry: &Self| {
            let unmapped = entry.sequence == ReferenceContext::UNMAPPED_UNPLACED_ID;
            (
                unmapped,
                entry.sequence,
                if unmapped { 0 } else { entry.start },
                entry.container,
                entry.slice,
            )
        };
        key(self).cmp(&key(other)) as i32
    }
    pub fn intersect(a: &Self, b: &Self) -> bool {
        if a.sequence != b.sequence || a.sequence == ReferenceContext::UNMAPPED_UNPLACED_ID {
            return false;
        }
        let a_end = a.start.wrapping_add(a.span);
        let b_end = b.start.wrapping_add(b.span);
        let distance = a
            .start
            .wrapping_add(a_end)
            .wrapping_sub(b.start)
            .wrapping_sub(b_end);
        distance.wrapping_abs() < a.span.wrapping_add(b.span)
    }
    pub const fn getSequenceId(&self) -> i32 {
        self.sequence
    }
    pub const fn getAlignmentStart(&self) -> i32 {
        self.start
    }
    pub const fn getAlignmentSpan(&self) -> i32 {
        self.span
    }
    pub const fn getContainerStartByteOffset(&self) -> i64 {
        self.container
    }
    pub const fn getSliceByteOffsetFromCompressionHeaderStart(&self) -> i32 {
        self.slice
    }
    pub const fn getSliceByteSize(&self) -> i32 {
        self.size
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        let offset_hash = (self.container ^ (self.container >> 32)) as i32;
        [self.start, self.span, offset_hash, self.slice, self.size]
            .into_iter()
            .fold(self.sequence, |n, v| n.wrapping_mul(31).wrapping_add(v))
    }
}
impl FromStr for CRAIEntry {
    type Err = CRAMException;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::fromString(s)
    }
}
impl fmt::Display for CRAIEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut buffer = [0; 80];
        f.write_str(
            std::str::from_utf8(self.serializeToString(&mut buffer)).map_err(|_| fmt::Error)?,
        )
    }
}
