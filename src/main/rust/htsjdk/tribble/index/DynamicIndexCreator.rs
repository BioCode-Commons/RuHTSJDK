/*
 * Copyright (c) 2010, The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */

//! Build linear and interval indexes in one pass. The scoring model estimates
//! records per lookup. It minimizes that estimate for seek time and maximizes
//! it when selecting the smaller index.
#![allow(non_snake_case)]

use super::{
    interval::IntervalIndexCreator, linear::LinearIndexCreator, IndexBalanceApproach, IndexCreator,
    IndexType, LoadedIndex,
};
use crate::htsjdk::{
    samtools::{util::HistogramKey, SAMSequenceDictionary},
    tribble::{util::RunningStat, Feature},
};
use std::{io, path::Path};

pub struct DynamicIndexCreator {
    approach: IndexBalanceApproach,
    linear: LinearIndexCreator,
    interval: IntervalIndexCreator,
    longest: i32,
    count: i64,
    bases_seen: i64,
    last_start: Option<i32>,
    stats: RunningStat,
}

impl DynamicIndexCreator {
    pub fn new(path: impl AsRef<Path>, approach: IndexBalanceApproach) -> Self {
        let (linear, interval) = Self::getIndexCreators(path.as_ref(), approach);
        Self {
            approach,
            linear,
            interval,
            longest: 0,
            count: 0,
            bases_seen: 0,
            last_start: None,
            stats: RunningStat::new(),
        }
    }

    fn getIndexCreators(
        path: &Path,
        approach: IndexBalanceApproach,
    ) -> (LinearIndexCreator, IntervalIndexCreator) {
        let mut width = LinearIndexCreator::DEFAULT_BIN_WIDTH;
        let mut records = IntervalIndexCreator::DEFAULT_FEATURE_COUNT;
        if approach == IndexBalanceApproach::FOR_SEEK_TIME {
            width = (width / 4).max(200);
            records = (records / 8).max(20);
        }
        (
            LinearIndexCreator::withBinSize(path, width),
            IntervalIndexCreator::withFeaturesPerInterval(path, records),
        )
    }

    pub fn addProperty(&mut self, key: &str, value: &str) {
        self.linear.addProperty(key, value);
        self.interval.addProperty(key, value);
    }

    fn scoreIndexes(&self) -> (f64, f64) {
        let density = self.count as f64 / self.bases_seen as f64;
        let width = f64::from(self.linear.getBinSize());
        let linear = width * density * (f64::from(self.longest) / width).ceil();
        (linear, f64::from(self.interval.getFeaturesPerInterval()))
    }

    fn getMinIndex((linear, interval): (f64, f64), approach: IndexBalanceApproach) -> IndexType {
        // Java orders a NaN above every finite score. In an exact tie the
        // last creator put into the score map wins. Use construction order
        // here since the JVM's enum identity hashes have no stable ordering.
        let pick_linear = match approach {
            IndexBalanceApproach::FOR_SIZE => linear.is_nan() || linear > interval,
            IndexBalanceApproach::FOR_SEEK_TIME => linear < interval,
        };
        if pick_linear {
            IndexType::LINEAR
        } else {
            IndexType::INTERVAL_TREE
        }
    }
}

impl IndexCreator for DynamicIndexCreator {
    type Output = LoadedIndex;

    fn addFeature(&mut self, feature: &dyn Feature, position: i64) -> io::Result<()> {
        self.count = self.count.wrapping_add(1);
        let start = feature.getStart();
        // The upstream heuristic detects a contig change by a decreasing
        // start coordinate, even when the contig name has changed earlier.
        let distance = self
            .last_start
            .map(|last| start.wrapping_sub(last))
            .filter(|&delta| delta >= 0)
            .unwrap_or(start);
        self.bases_seen = self.bases_seen.wrapping_add(i64::from(distance));
        self.longest = self
            .longest
            .max(feature.getEnd().wrapping_sub(start).wrapping_add(1));
        // The metadata tracks the running maximum rather than individual spans.
        self.stats.push(f64::from(self.longest));
        self.linear.addFeature(feature, position)?;
        self.interval.addFeature(feature, position)?;
        self.last_start = Some(start);
        Ok(())
    }

    fn requiresIndexSequenceDictionary(&self) -> bool {
        true
    }
    fn setIndexSequenceDictionary(&mut self, dict: &SAMSequenceDictionary) {
        self.linear.setIndexSequenceDictionary(dict);
        self.interval.setIndexSequenceDictionary(dict);
    }

    fn finalizeIndex(&mut self, end: i64) -> io::Result<Self::Output> {
        let selected = Self::getMinIndex(self.scoreIndexes(), self.approach);
        let stats = [
            ("FEATURE_LENGTH_MEAN", self.stats.mean().histogramText()),
            (
                "FEATURE_LENGTH_STD_DEV",
                self.stats.standardDeviation().histogramText(),
            ),
            (
                "MEAN_FEATURE_VARIANCE",
                self.stats.variance().histogramText(),
            ),
            ("FEATURE_COUNT", self.count.to_string()),
        ];
        if selected == IndexType::LINEAR {
            for (key, value) in stats {
                self.linear.addProperty(key, &value);
            }
            self.linear.finalizeIndex(end).map(LoadedIndex::Linear)
        } else {
            for (key, value) in stats {
                self.interval.addProperty(key, &value);
            }
            self.interval
                .finalizeIndex(end)
                .map(LoadedIndex::IntervalTree)
        }
    }
}
