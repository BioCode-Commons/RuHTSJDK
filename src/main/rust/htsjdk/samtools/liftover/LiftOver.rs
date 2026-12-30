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

//! Map one-based inclusive intervals through indexed UCSC chains.
//! A unique qualifying chain is required. Diagnostics also include chains
//! whose covered span intersects a query only in a gap.
#![allow(non_snake_case)]
use super::super::{
    util::{BufferedLineReader, Interval, Log, OverlapDetector, TupleElement},
    SAMSequenceDictionary,
};
use super::{Chain, ChainError};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    fmt,
    io::Read,
    path::Path,
    sync::Arc,
};

type Result<T> = std::result::Result<T, ChainError>;

#[derive(Clone, Debug, PartialEq)]
pub struct PartialLiftover {
    pub fromInterval: Interval,
    pub toInterval: Option<Interval>,
    pub chainId: i32,
    pub percentLiftedOver: f32,
}
impl PartialLiftover {
    pub fn new(
        fromInterval: Interval,
        toInterval: Interval,
        chainId: i32,
        percentLiftedOver: f32,
    ) -> Self {
        Self {
            fromInterval,
            toInterval: Some(toInterval),
            chainId,
            percentLiftedOver,
        }
    }
    pub fn gap(fromInterval: Interval, chainId: i32) -> Self {
        Self {
            fromInterval,
            toInterval: None,
            chainId,
            percentLiftedOver: 0.0,
        }
    }
}
impl fmt::Display for PartialLiftover {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} (len {})=>",
            self.fromInterval,
            self.fromInterval.length()
        )?;
        if let Some(to) = &self.toInterval {
            // Use the same Java 17 float spelling as the SAM tag writer.
            let mut percent = String::new();
            super::super::text_tag_codec::format_float(self.percentLiftedOver, &mut percent);
            write!(
                f,
                "{to}({}) using chain {} ; pct matched {}",
                to.getStrand().encode(),
                self.chainId,
                percent
            )
        } else {
            write!(f, "null using chain {}", self.chainId)
        }
    }
}

struct Intersection {
    length: i32,
    start: i32,
    end: i32,
}
impl LiftOver {
    // The intersection already carries the offsets applied to the two
    // target blocks. Strand reversal happens before conversion to 1-based.
    fn createToInterval(
        intervalName: Option<&str>,
        sourceNegativeStrand: bool,
        chain: &Chain,
        hit: &Intersection,
    ) -> Result<Interval> {
        let (mut start, mut end) = (hit.start, hit.end);
        if end <= start || start < 0 {
            return Err(ChainError::sam(format!(
                "Something strange lifting over interval {}",
                intervalName.unwrap_or("null")
            )));
        }
        if chain.toOppositeStrand {
            (start, end) = (
                chain.toSequenceSize.wrapping_sub(end),
                chain.toSequenceSize.wrapping_sub(start),
            );
        }
        Ok(Interval::withStrandAndName(
            chain.toSequenceName.as_str(),
            start.wrapping_add(1),
            end,
            chain.toOppositeStrand ^ sourceNegativeStrand,
            intervalName,
        ))
    }

    fn targetIntersection(chain: &Chain, interval: &Interval) -> Result<Option<Intersection>> {
        let start = interval.getStart().wrapping_sub(1);
        let end = interval.getEnd();
        let blocks = chain.getBlocks();
        // Validation establishes monotone block ends for ordinary chains.
        // Preserve the linear scan for unusual non-positive or wrapping blocks.
        let first = if chain.sorted_blocks {
            blocks.partition_point(|b| b.getFromEnd() <= start)
        } else {
            0
        };
        let mut result = Intersection {
            length: 0,
            start: 0,
            end: 0,
        };
        let mut found = false;
        for block in &blocks[first..] {
            if block.fromStart >= end {
                break;
            }
            let block_end = block.getFromEnd();
            if block_end <= start {
                continue;
            }
            let begin = start.max(block.fromStart);
            let stop = end.min(block_end);
            if !found {
                result.start = block
                    .toStart
                    .wrapping_add(begin.wrapping_sub(block.fromStart));
                found = true;
            }
            result.end = block.getToEnd().wrapping_sub(block_end.wrapping_sub(stop));
            let n = stop.wrapping_sub(begin);
            if n <= 0 {
                return Err(ChainError::sam("Should have been some intersection."));
            }
            result.length = result.length.wrapping_add(n);
        }
        Ok((result.length != 0).then_some(result))
    }
}
fn check(interval: &Interval) -> Result<()> {
    if interval.length() == 0 {
        return Err(ChainError::argument(format!(
            "Zero-length interval cannot be lifted over.  Interval: {}",
            interval.getName().unwrap_or("null")
        )));
    }
    Ok(())
}

pub struct LiftOver {
    chains: OverlapDetector<Arc<Chain>>,
    contigs: HashMap<String, HashSet<String>>,
    minimum: f64,
    log_failed: bool,
    failed: Cell<i64>,
}
impl LiftOver {
    pub const DEFAULT_LIFTOVER_MINMATCH: f64 = 0.95;
    pub fn new(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self::fromChains(Chain::loadChains(path)?))
    }
    pub fn fromInputStream(input: impl Read, sourceName: &str) -> Result<Self> {
        let mut reader = BufferedLineReader::new(input);
        Ok(Self::fromChains(Chain::loadChainsFromReader(
            &mut reader,
            sourceName,
        )?))
    }
    pub fn fromChains(chains: OverlapDetector<Arc<Chain>>) -> Self {
        let mut contigs = HashMap::<String, HashSet<String>>::new();
        for chain in chains.getAll() {
            contigs
                .entry(chain.fromSequenceName.clone())
                .or_default()
                .insert(chain.toSequenceName.clone());
        }
        Self {
            chains,
            contigs,
            minimum: Self::DEFAULT_LIFTOVER_MINMATCH,
            log_failed: true,
            failed: Cell::new(0),
        }
    }
    pub fn getContigMap(&self) -> &HashMap<String, HashSet<String>> {
        &self.contigs
    }
    pub fn validateToSequences(&self, dictionary: &SAMSequenceDictionary) -> Result<()> {
        for chain in ordered(self.chains.getAll(), true) {
            if dictionary
                .getSequence(chain.toSequenceName.as_str())
                .is_none()
            {
                return Err(ChainError::sam(format!(
                    "Sequence {} from chain file is not found in sequence dictionary.",
                    chain.toSequenceName
                )));
            }
        }
        Ok(())
    }
    pub fn setShouldLogFailedIntervalsBelowThreshold(&mut self, value: bool) {
        self.log_failed = value
    }
    pub fn getFailedIntervalsBelowThreshold(&self) -> i64 {
        self.failed.get()
    }
    pub fn resetFailedIntervalsBelowThresholdCounter(&self) {
        self.failed.set(0)
    }
    pub fn getLiftOverMinMatch(&self) -> f64 {
        self.minimum
    }
    pub fn setLiftOverMinMatch(&mut self, value: f64) {
        self.minimum = value
    }
    pub fn liftOver(&self, interval: &Interval) -> Result<Option<Interval>> {
        self.liftOverWithMinMatch(interval, self.minimum)
    }
    pub fn liftOverWithMinMatch(
        &self,
        interval: &Interval,
        liftOverMinMatch: f64,
    ) -> Result<Option<Interval>> {
        check(interval)?;
        let required = liftOverMinMatch * f64::from(interval.length());
        let mut candidate = None;
        let mut below = false;
        for chain in ordered(self.chains.getOverlaps(interval), false) {
            let Some(hit) = Self::targetIntersection(&chain, interval)? else {
                continue;
            };
            if f64::from(hit.length) >= required {
                if candidate.is_some() {
                    return Ok(None);
                }
                candidate = Some((chain, hit));
            } else {
                below = true;
                if self.log_failed {
                    Log::getInstance("LiftOver").infoLazy(||format!(
                        "Interval {} failed to match chain {} because intersection length {} < minMatchSize {} ({} < {})",
                        interval.getName().unwrap_or("null"),chain.id,hit.length,number_text(required),
                        number_text(hit.length as f32 /interval.length() as f32),number_text(liftOverMinMatch)));
                }
            }
        }
        match candidate {
            Some((chain, hit)) => Self::createToInterval(
                interval.getName(),
                interval.isNegativeStrand(),
                &chain,
                &hit,
            )
            .map(Some),
            None => {
                if below {
                    self.failed.set(self.failed.get().wrapping_add(1))
                }
                Ok(None)
            }
        }
    }
    pub fn diagnosticLiftover(&self, interval: &Interval) -> Result<Vec<PartialLiftover>> {
        check(interval)?;
        let mut reports = Vec::new();
        for chain in ordered(self.chains.getOverlaps(interval), false) {
            let from = interval
                .intersect(&chain.interval)
                .map_err(ChainError::argument)?;
            let report = match Self::targetIntersection(&chain, &from)? {
                Some(hit) => PartialLiftover::new(
                    from,
                    Self::createToInterval(
                        interval.getName(),
                        interval.isNegativeStrand(),
                        &chain,
                        &hit,
                    )?,
                    chain.id,
                    hit.length as f32 / interval.length() as f32,
                ),
                None => PartialLiftover::gap(from, chain.id),
            };
            reports.push(report);
        }
        Ok(reports)
    }
}

// The Java API iterates a HashSet built from interval-tree order. Recreate
// ordinary bucket ordering and the insertion order of equal bucket keys.
// The API does not guarantee ordering of collision trees across runtimes.
fn mask(count: usize) -> usize {
    let mut n = 16usize;
    while n < (1 << 30) && count > n - (n >> 2) {
        n *= 2
    }
    n - 1
}
fn bucket(hash: i32, mask: usize) -> usize {
    let h = hash as u32;
    (h ^ (h >> 16)) as usize & mask
}
fn ordered(entries: HashSet<Arc<Chain>>, multiple_contigs: bool) -> Vec<Arc<Chain>> {
    let mut values: Vec<_> = entries.into_iter().collect();
    if values.len() < 2 {
        return values;
    }
    values.sort_by_key(|c| (c.fromChainStart, c.fromChainEnd, c.ordinal));
    if multiple_contigs {
        let mut first = HashMap::<String, usize>::new();
        for c in &values {
            let n = first.entry(c.fromSequenceName.clone()).or_insert(c.ordinal);
            *n = (*n).min(c.ordinal);
        }
        let cap = mask(first.len());
        values.sort_by_cached_key(|c| {
            (
                bucket(c.fromSequenceName.javaHashCode(), cap),
                first[&c.fromSequenceName],
            )
        });
    }
    // Equal coordinates share an inner overlap set at one tree node.
    for group in values.chunk_by_mut(|a, b| a.interval == b.interval) {
        if group.len() > 1 {
            let cap = mask(group.len());
            group.sort_by_key(|c| bucket(c.hashCode(), cap));
        }
    }
    let cap = mask(values.len());
    values.sort_by_key(|c| bucket(c.hashCode(), cap));
    values
}

fn number_text<T: fmt::Display + fmt::LowerExp + Into<f64> + Copy>(value: T) -> String {
    let n = value.into();
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return (if n.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        })
        .into();
    }
    if n != 0.0 && !(0.001..10_000_000.0).contains(&n.abs()) {
        let mut text = format!("{value:e}");
        if !text.contains('.') {
            text = format!("{value:.1e}")
        }
        text.replace('e', "E")
    } else {
        let mut text = value.to_string();
        if !text.contains('.') {
            text.push_str(".0")
        }
        text
    }
}
