/*
 * Copyright (c) 2007-2010 by The Broad Institute, Inc. and the Massachusetts Institute of Technology.
 * All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL), Version 2.1 which
 * is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR WARRANTIES OF
 * ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING, WITHOUT LIMITATION, WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT
 * OR OTHER DEFECTS, WHETHER OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR
 * RESPECTIVE TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES OF
 * ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES, ECONOMIC
 * DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER THE BROAD OR MIT SHALL
 * BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT SHALL KNOW OF THE POSSIBILITY OF THE
 * FOREGOING.
 */

//! Group features by count within each contig, then index the resulting
//! spans and their half-open file ranges in a Tribble interval tree.
#![allow(non_snake_case)]

use super::{Interval, IntervalChrIndex, IntervalTreeIndex};
use crate::htsjdk::{
    samtools::SAMSequenceDictionary,
    tribble::{
        index::{Block, ChrIndex, IndexCreator, MutableIndex, TribbleIndexCreator},
        Feature,
    },
};
use std::{
    io,
    path::{Path, PathBuf},
};

struct MutableInterval {
    start: i32,
    stop: i32,
    offset: i64,
}

pub struct IntervalIndexCreator {
    input_path: PathBuf,
    features_per_interval: i32,
    feature_count: i32,
    metadata: TribbleIndexCreator,
    chromosomes: Vec<IntervalChrIndex>,
    intervals: Vec<MutableInterval>,
}

impl IntervalIndexCreator {
    pub const DEFAULT_FEATURE_COUNT: i32 = 600;

    pub fn new(path: impl AsRef<Path>) -> Self {
        Self::withFeaturesPerInterval(path, Self::DEFAULT_FEATURE_COUNT)
    }

    pub fn withFeaturesPerInterval(path: impl AsRef<Path>, features_per_interval: i32) -> Self {
        Self {
            input_path: path.as_ref().to_owned(),
            features_per_interval,
            feature_count: 0,
            metadata: TribbleIndexCreator::new(),
            chromosomes: Vec::new(),
            intervals: Vec::new(),
        }
    }

    pub fn getFeaturesPerInterval(&self) -> i32 {
        self.features_per_interval
    }

    pub fn addProperty(&mut self, key: &str, value: &str) {
        self.metadata.addProperty(key, value);
    }

    fn add_intervals_to_last_chr(&mut self, current_position: i64) {
        if let Some(chr) = self.chromosomes.last_mut() {
            for (i, interval) in self.intervals.iter().enumerate() {
                let end = self
                    .intervals
                    .get(i + 1)
                    .map_or(current_position, |next| next.offset);
                let block = Block::new(interval.offset, end.wrapping_sub(interval.offset));
                chr.insert(Interval::withBlock(interval.start, interval.stop, block));
            }
        }
    }
}

impl IndexCreator for IntervalIndexCreator {
    type Output = IntervalTreeIndex;

    fn requiresIndexSequenceDictionary(&self) -> bool {
        true
    }
    fn setIndexSequenceDictionary(&mut self, dict: &SAMSequenceDictionary) {
        self.metadata.setIndexSequenceDictionary(dict);
    }

    fn addFeature(&mut self, feature: &dyn Feature, file_position: i64) -> io::Result<()> {
        let name = feature
            .getContig()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Feature has no contig"))?;
        if self
            .chromosomes
            .last()
            .is_none_or(|last| last.getName() != name)
        {
            self.add_intervals_to_last_chr(file_position);
            self.chromosomes.push(IntervalChrIndex::withName(name));
            self.intervals.clear();
        }
        if self.feature_count >= self.features_per_interval || self.intervals.is_empty() {
            let start = feature.getStart();
            if start < 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Start must be greater than 0!",
                ));
            }
            self.intervals.push(MutableInterval {
                start,
                stop: 0,
                offset: file_position,
            });
            self.feature_count = 0;
        }
        let last = self.intervals.last_mut().expect("active interval");
        last.stop = last.stop.max(feature.getEnd());
        self.feature_count = self.feature_count.wrapping_add(1);
        Ok(())
    }

    fn finalizeIndex(&mut self, final_file_position: i64) -> io::Result<Self::Output> {
        let mut index = IntervalTreeIndex::new(&self.input_path)?;
        self.add_intervals_to_last_chr(final_file_position);
        index.setChrIndex(self.chromosomes.iter().cloned());
        for (key, value) in self.metadata.getProperties() {
            index.addProperty(key, value);
        }
        index.finalizeIndex()?;
        Ok(index)
    }
}
