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

//! Read, look up and write samtools faidx text indices in insertion order.
#![allow(non_snake_case)]

use super::super::util::decode_utf8;
use super::FastaSequenceIndexEntry;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Debug, Default, Eq)]
pub struct FastaSequenceIndex {
    entries: Vec<FastaSequenceIndexEntry>,
    lookup: HashMap<Arc<str>, usize>,
}

impl FastaSequenceIndex {
    /// The protected empty constructor in Java.
    pub fn new() -> Self {
        Self::default()
    }

    /// Java File and Path constructors, for uncompressed UTF-8 index files.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let metadata = path.metadata().map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("Cannot read non-existent file: {}", file_uri(path, false)),
            )
        })?;
        if metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Cannot read file because it is a directory: {}",
                    file_uri(path, true)
                ),
            ));
        }
        let input = File::open(path).map_err(|err| {
            let message = if err.kind() == io::ErrorKind::PermissionDenied {
                format!("File exists but is not readable: {}", file_uri(path, false))
            } else {
                format!("Fasta index file could not be opened: {}", path.display())
            };
            io::Error::new(err.kind(), message)
        })?;
        Self::fromReader(input)
    }

    /// Java InputStream constructor. An owned reader is dropped before return.
    /// A borrowed reader stays open for its owner.
    pub fn fromReader(input: impl Read) -> io::Result<Self> {
        let mut reader = BufReader::new(input);
        let mut index = Self::new();
        let mut bytes = Vec::new();
        let mut pending_blank = None;
        loop {
            bytes.clear();
            // Scanner treats a source I/O failure as the end of the decoded
            // prefix. It does not flush an incomplete character on failure.
            let failed = reader.read_until(b'\n', &mut bytes).is_err();
            if failed {
                truncate_incomplete(&mut bytes);
            }
            if bytes.is_empty() {
                break;
            }
            let terminated = bytes.last() == Some(&b'\n');
            if terminated {
                bytes.pop();
                if bytes.last() == Some(&b'\r') {
                    bytes.pop();
                }
            }
            let block = match std::str::from_utf8(&bytes) {
                Ok(text) => Cow::Borrowed(text),
                Err(_) => Cow::Owned(decode_utf8(std::mem::take(&mut bytes))),
            };
            let mut lines = block
                .split(['\r', '\u{85}', '\u{2028}', '\u{2029}'])
                .peekable();
            while let Some(line) = lines.next() {
                // Scanner.hasNext() ignores trailing whitespace. A blank line
                // before another token still fails findInLine at that line.
                if line.chars().all(java_whitespace) {
                    pending_blank.get_or_insert_with(|| line.to_owned());
                    continue;
                }
                if let Some(blank) = pending_blank {
                    return Err(invalid_line(&blank));
                }
                let entry = parse_line(line, terminated || lines.peek().is_some(), index.size())?;
                index
                    .add(entry)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
            }
            if failed {
                break;
            }
        }
        Ok(index)
    }

    /// The protected add method inserts before reporting duplicate names.
    /// Replacing an entry keeps its previous iteration position.
    pub fn add(&mut self, entry: FastaSequenceIndexEntry) -> Result<(), String> {
        if let Some(&slot) = self.lookup.get(entry.getContig()) {
            self.entries[slot] = entry;
            return Err(format!(
                "Contig '{}' already exists in fasta index.",
                self.entries[slot].getContig()
            ));
        }
        self.lookup.insert(entry.contig.clone(), self.entries.len());
        self.entries.push(entry);
        Ok(())
    }

    /// Remove the old key, update the caller's entry and append it under the
    /// new key. Pass a clone from getIndexEntry to retain the original ordinal.
    pub fn rename(
        &mut self,
        entry: &mut FastaSequenceIndexEntry,
        new_name: impl Into<Arc<str>>,
    ) -> Result<(), String> {
        if let Some(slot) = self.lookup.remove(entry.getContig()) {
            self.entries.remove(slot);
            for i in slot..self.entries.len() {
                self.lookup.insert(self.entries[i].contig.clone(), i);
            }
        }
        entry.setContig(new_name);
        self.add(entry.clone())
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    /// Objects.hash(sequenceEntries) adds 31 to the Java map hash. Each
    /// key's hash XOR the entry's contig hash is zero.
    pub const fn hashCode(&self) -> i32 {
        31
    }

    /// Write the five tab-separated columns in entry order, with LF line endings.
    pub fn write(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let mut output = BufWriter::new(File::create(path)?);
        self.writeTo(&mut output)?;
        output.flush()
    }

    /// Stream counterpart to write. Flushing a borrowed writer remains the
    /// responsibility of its owner.
    pub(crate) fn writeTo(&self, mut output: impl Write) -> io::Result<()> {
        for entry in self {
            writeln!(
                output,
                "{}\t{}\t{}\t{}\t{}",
                entry.getContig(),
                entry.getSize(),
                entry.getLocation(),
                entry.getBasesPerLine(),
                entry.getBytesPerLine()
            )?;
        }
        Ok(())
    }

    pub fn hasIndexEntry(&self, contig_name: &str) -> bool {
        self.lookup.contains_key(contig_name)
    }

    pub fn getIndexEntry(&self, contig_name: &str) -> Result<&FastaSequenceIndexEntry, String> {
        self.lookup
            .get(contig_name)
            .map(|&slot| &self.entries[slot])
            .ok_or_else(|| format!("Unable to find entry for contig: {contig_name}"))
    }

    pub fn iterator(&self) -> std::slice::Iter<'_, FastaSequenceIndexEntry> {
        self.entries.iter()
    }

    pub fn size(&self) -> i32 {
        self.entries.len() as i32
    }
}

impl PartialEq for FastaSequenceIndex {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl Hash for FastaSequenceIndex {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.entries.hash(state);
    }
}

impl<'a> IntoIterator for &'a FastaSequenceIndex {
    type Item = &'a FastaSequenceIndexEntry;
    type IntoIter = std::slice::Iter<'a, FastaSequenceIndexEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.iterator()
    }
}

impl IntoIterator for FastaSequenceIndex {
    type Item = FastaSequenceIndexEntry;
    type IntoIter = std::vec::IntoIter<FastaSequenceIndexEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

fn truncate_incomplete(bytes: &mut Vec<u8>) {
    let tail = &bytes[bytes.len().saturating_sub(3)..];
    if let Some(i) = tail.iter().rposition(|b| b & 0xc0 != 0x80) {
        let suffix = &tail[i..];
        if matches!(suffix, [0xed, 0xa0..=0xbf])
            || std::str::from_utf8(suffix).is_err_and(|err| err.error_len().is_none())
        {
            bytes.truncate(bytes.len() - suffix.len());
        }
    }
}

fn invalid_line(line: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("Found invalid line in index file:{line}"),
    )
}

fn java_whitespace(c: char) -> bool {
    match c {
        '\u{1c}'..='\u{1f}' => true,
        '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}' => false,
        _ => c.is_whitespace(),
    }
}

// The Java regex and SAMSequenceRecord.truncateSequenceName both use ASCII \s.
fn separator(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

// findInLine uses a greedy contig capture followed by tabs, four unsigned
// decimal fields separated by whitespace, and no end-of-line anchor.
fn fields(line: &str) -> Option<(&str, [&str; 4], bool)> {
    'candidate: for (offset, _) in line.rmatch_indices('\t') {
        if offset == 0 {
            continue;
        }
        let mut remaining = &line[offset + 1..];
        let mut numbers = [""; 4];
        for (i, field) in numbers.iter_mut().enumerate() {
            if i > 0 {
                let digits = remaining.trim_start_matches(separator);
                if digits.len() == remaining.len() {
                    continue 'candidate;
                }
                remaining = digits;
            }
            let length = remaining.bytes().take_while(u8::is_ascii_digit).count();
            if length == 0 {
                continue 'candidate;
            }
            *field = &remaining[..length];
            remaining = &remaining[length..];
        }
        let contig = &line[..offset];
        let end = contig.find(separator).unwrap_or(contig.len());
        return Some((&contig[..end], numbers, remaining.is_empty()));
    }
    None
}

fn parse_line(line: &str, terminated: bool, ordinal: i32) -> io::Result<FastaSequenceIndexEntry> {
    let (contig, [size, location, bases, bytes], at_end) =
        fields(line).ok_or_else(|| invalid_line(line))?;
    // After findInLine, Java calls Scanner.nextLine before converting numbers.
    if at_end && !terminated {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "No line found",
        ));
    }
    fn number<T: std::str::FromStr>(value: &str) -> io::Result<T> {
        value.parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("For input string: \"{value}\""),
            )
        })
    }
    let size = number(size)?;
    Ok(FastaSequenceIndexEntry::new(
        contig,
        number(location)?,
        size,
        number(bases)?,
        number(bytes)?,
        ordinal,
    ))
}

// Local Unix Path.toUri formatting used by IOUtil.assertFileIsReadable.
fn file_uri(path: &Path, directory: bool) -> String {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut uri = String::from("file://");
    const HEX: &[u8] = b"0123456789ABCDEF";
    for &byte in absolute.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'():@&=+$,;/".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push('%');
            uri.push(char::from(HEX[(byte >> 4) as usize]));
            uri.push(char::from(HEX[(byte & 15) as usize]));
        }
    }
    if directory && !uri.ends_with('/') {
        uri.push('/');
    }
    uri
}
