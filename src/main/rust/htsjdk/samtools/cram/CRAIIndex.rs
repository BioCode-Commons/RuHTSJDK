//! An in-memory CRAI index. Insertion order is retained for callers and
//! mergers. The text writer and query methods produce stable sorted views.
#![allow(non_snake_case)]

use super::{
    structure::{CompressorCache, Container},
    BAIEntry, CRAIEntry, CRAMException,
};
use crate::htsjdk::samtools::{
    seekablestream::SeekableMemoryStream, util::FileExtensions, CRAMBAIIndexer, CRAMCRAIIndexer,
    SAMFileHeader, SAMSequenceDictionary, SortOrder,
};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

#[derive(Default)]
pub struct CRAIIndex {
    entries: Vec<CRAIEntry>,
    cache: CompressorCache,
}

impl CRAIIndex {
    #[deprecated(note = "Use FileExtensions::CRAM_INDEX")]
    pub const CRAI_INDEX_SUFFIX: &'static str = FileExtensions::CRAM_INDEX;

    pub fn new() -> Self {
        Self::default()
    }
    pub fn addEntry(&mut self, entry: CRAIEntry) {
        self.entries.push(entry);
    }
    pub fn addEntries(&mut self, entries: impl AsRef<[CRAIEntry]>) {
        self.entries.extend_from_slice(entries.as_ref());
    }
    pub fn getCRAIEntries(&self) -> &[CRAIEntry] {
        &self.entries
    }
    pub fn getCRAIEntriesMut(&mut self) -> &mut Vec<CRAIEntry> {
        &mut self.entries
    }

    /// Write plain six-column CRAI text without changing the list.
    pub fn writeIndex(&self, output: &mut (impl Write + ?Sized)) -> io::Result<()> {
        let mut ordered: Vec<_> = self.entries.iter().collect();
        ordered.sort_by(|a, b| a.compareTo(b).cmp(&0));
        for entry in ordered {
            entry.writeToStream(output)?;
        }
        Ok(())
    }

    pub fn processContainer(&mut self, container: &Container) -> io::Result<()> {
        self.entries
            .extend(container.getCRAIEntries(&mut self.cache)?);
        Ok(())
    }

    pub fn openCraiPathAsBaiStream(
        path: impl AsRef<Path>,
        dictionary: &SAMSequenceDictionary,
    ) -> io::Result<SeekableMemoryStream> {
        Self::openCraiFileAsBaiStream(File::open(path)?, dictionary)
    }

    pub fn openCraiFileAsBaiStream(
        input: impl Read,
        dictionary: &SAMSequenceDictionary,
    ) -> io::Result<SeekableMemoryStream> {
        Self::as_bai_stream(CRAMCRAIIndexer::readIndex(input)?, dictionary)
    }

    pub(in crate::htsjdk::samtools) fn as_bai_stream(
        mut index: Self,
        dictionary: &SAMSequenceDictionary,
    ) -> io::Result<SeekableMemoryStream> {
        index.entries.sort_by(|a, b| a.compareTo(b).cmp(&0));
        let mut header = SAMFileHeader::withSequenceDictionary(dictionary.clone());
        header.setSortOrder(SortOrder::coordinate);
        let mut bytes = Vec::new();
        {
            let mut writer = CRAMBAIIndexer::new(&mut bytes, &header)?;
            for row in &index.entries {
                let entry = BAIEntry::fromCRAIEntry(row)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                writer.processBAIEntry(&entry)?;
            }
            writer.finish()?;
        }
        Ok(SeekableMemoryStream::new(bytes, "CRAI to BAI converter"))
    }

    pub fn find(
        entries: &[CRAIEntry],
        sequence: i32,
        start: i32,
        span: i32,
    ) -> Result<Vec<CRAIEntry>, CRAMException> {
        let all = start < 1 || span < 1;
        let query = CRAIEntry::new(sequence, start, span, 1, 1, 1)?;
        let mut matches: Vec<_> = entries
            .iter()
            .copied()
            .filter(|row| {
                row.getSequenceId() == sequence && (all || CRAIEntry::intersect(row, &query))
            })
            .collect();
        matches.sort_by(|a, b| a.compareTo(b).cmp(&0));
        Ok(matches)
    }

    pub fn getLeftmost(entries: Option<&[CRAIEntry]>) -> Option<&CRAIEntry> {
        entries?.iter().min_by(|a, b| a.compareTo(b).cmp(&0))
    }

    /// Binary search with the same treatment of negative IDs as HTSJDK.
    /// The backward scan skips -1 specifically, including on malformed lists.
    pub fn findLastAlignedEntry(entries: &[CRAIEntry]) -> i32 {
        let mut low = 0;
        let mut high = entries.len();
        while low < high {
            let mid = low + (high - low - 1) / 2;
            if entries[mid].getSequenceId() >= 0 {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        if low == entries.len() {
            return low as i32 - 1;
        }
        let mut result = low as i32;
        while result >= 0 && entries[result as usize].getSequenceId() == -1 {
            result -= 1;
        }
        result
    }
}
