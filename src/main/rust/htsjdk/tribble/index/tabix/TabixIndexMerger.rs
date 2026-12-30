/*
 * The MIT License
 *
 * Copyright (c) 2018 The Broad Institute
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

//! Merge indexes for independently compressed, consecutive VCF parts.
//! Offsets use the lengths of the compressed header and preceding parts.
#![allow(non_snake_case)]

use super::{tabix_index_creator::invalid, TabixFormat, TabixIndex};
use crate::htsjdk::{
    samtools::{
        util::BlockCompressedFilePointerUtil as Pointer, Bin, BinningIndexContent,
        BinningIndexContentBinList, IndexMerger, LinearIndex,
    },
    tribble::index::Index,
};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

pub struct TabixIndexMerger<W: Write> {
    output: Option<W>,
    lengths: Vec<i64>,
    indexes: Vec<TabixIndex>,
}

impl<W: Write> TabixIndexMerger<W> {
    pub fn new(output: W, header_length: i64) -> io::Result<Self> {
        Ok(Self {
            output: Some(output),
            lengths: vec![header_length],
            indexes: Vec::new(),
        })
    }
    pub fn processIndex(&mut self, index: &TabixIndex, part_length: i64) -> io::Result<()> {
        // HTSJDK records the length even if a later compatibility check fails.
        self.lengths.push(part_length);
        if let Some(first) = self.indexes.first() {
            if index.getFormatSpec() != first.getFormatSpec() {
                let label = |format: &TabixFormat| {
                    format!(
                        "htsjdk.tribble.index.tabix.TabixFormat@{:x}",
                        format.hashCode()
                    )
                };
                return Err(invalid(format!(
                    "Cannot merge tabix files with different formats, {} and {}.",
                    label(index.getFormatSpec()),
                    label(first.getFormatSpec())
                )));
            }
            if index.getSequenceNames() != first.getSequenceNames() {
                return Err(invalid(format!(
                    "Cannot merge tabix files with different sequence names, [{}] and [{}].",
                    index.getSequenceNames().join(", "),
                    first.getSequenceNames().join(", ")
                )));
            }
        }
        self.indexes.push(index.clone());
        Ok(())
    }

    fn mergeBinningIndexContent(
        reference: usize,
        indexes: &[TabixIndex],
        offsets: &[i64],
    ) -> io::Result<BinningIndexContent> {
        // Empty references still consume their part's offset.
        let entries: Vec<_> = indexes
            .iter()
            .zip(offsets)
            .filter_map(|(index, &offset)| {
                index.getIndices()[reference].as_ref().map(|c| (c, offset))
            })
            .collect();
        Ok(BinningIndexContent::new(
            reference as i32,
            merge_bins(&entries)?,
            merge_linear(reference as i32, &entries)?,
        ))
    }

    pub fn finish(&mut self, _data_file_length: i64) -> io::Result<()> {
        let first = self
            .indexes
            .first()
            .ok_or_else(|| invalid("Cannot merge zero tabix files"))?;
        let mut offsets = Vec::with_capacity(self.indexes.len());
        let mut total = 0_i64;
        for &part in self.lengths.iter().take(self.indexes.len()) {
            total = total.wrapping_add(part);
            offsets.push(total);
        }
        let names: Vec<_> = first
            .getSequenceNames()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut merged = Vec::with_capacity(names.len());
        for reference in 0..names.len() {
            merged.push(Some(Self::mergeBinningIndexContent(
                reference,
                &self.indexes,
                &offsets,
            )?));
        }
        let index = TabixIndex::new(*first.getFormatSpec(), names, merged)?;
        let output = self
            .output
            .take()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))?;
        index.writeCompressed(output)
    }
}

impl<W: Write> IndexMerger<TabixIndex> for TabixIndexMerger<W> {
    type Output = W;
    fn new(output: W, header_length: i64) -> io::Result<Self> {
        Self::new(output, header_length)
    }
    fn processIndex(&mut self, index: &TabixIndex, part_length: i64) -> io::Result<()> {
        self.processIndex(index, part_length)
    }
    fn finish(&mut self, data_file_length: i64) -> io::Result<()> {
        self.finish(data_file_length)
    }
}

// The two operations shared with HTSJDK's BAMIndexMerger. Group by array
// position before shifting, and write the surviving bins in ascending order.
fn merge_bins(parts: &[(&BinningIndexContent, i64)]) -> io::Result<BinningIndexContentBinList> {
    let mut groups: BTreeMap<i32, Vec<Bin>> = BTreeMap::new();
    let mut count = 0_i32;
    for &(part, offset) in parts {
        let bins = part.getBins();
        count = count.wrapping_add(bins.getNumberOfNonNullBins());
        for number in 0..=bins.maxBinNumber {
            if let Some(bin) = bins.getBin(number).map_err(invalid)? {
                let group = groups.entry(number).or_default();
                if !group.is_empty() {
                    count = count.wrapping_sub(1);
                }
                group.push(bin.shift(offset).map_err(invalid)?);
            }
        }
    }
    let mut merged = Vec::with_capacity(groups.len());
    for (_, mut bins) in groups {
        if bins.len() == 1 {
            merged.push(bins.pop());
            continue;
        }
        let reference = bins[0].getReferenceSequence();
        let number = bins[0].getBinNumber();
        let mut chunks = Vec::new();
        for bin in bins {
            if bin.getReferenceSequence() != reference {
                return Err(invalid(format!(
                    "Bins have different reference sequences, {} and {reference}.",
                    bin.getReferenceSequence()
                )));
            }
            if bin.getBinNumber() != number {
                return Err(invalid(format!(
                    "Bins have different numbers, {} and {number}.",
                    bin.getBinNumber()
                )));
            }
            chunks.extend_from_slice(bin.getChunkList());
        }
        chunks.sort_by(|a, b| a.compareTo(b).cmp(&0));
        let mut bin = Bin::new(reference, number);
        for chunk in chunks {
            bin.addChunk(chunk).map_err(invalid)?;
        }
        merged.push(Some(bin));
    }
    Ok(BinningIndexContentBinList::new(merged, count))
}

fn merge_linear(reference: i32, parts: &[(&BinningIndexContent, i64)]) -> io::Result<LinearIndex> {
    let mut entries: Vec<i64> = Vec::new();
    for &(part, offset) in parts {
        let index = part.getLinearIndex();
        if index.getIndexStart() != 0 {
            return Err(invalid(
                "Cannot merge linear indexes that don't all start at zero",
            ));
        }
        let values = index.getIndexEntries();
        if values.len() > entries.len() {
            entries.resize(values.len(), -1);
        }
        for (entry, &value) in entries.iter_mut().zip(values) {
            if *entry == -1 && value != -1 {
                *entry = Pointer::shift(value, offset).map_err(invalid)?;
            }
        }
    }
    let mut last = 0;
    for entry in &mut entries {
        if *entry == -1 {
            *entry = last;
        } else {
            last = *entry;
        }
    }
    Ok(LinearIndex::new(reference, 0, entries))
}
