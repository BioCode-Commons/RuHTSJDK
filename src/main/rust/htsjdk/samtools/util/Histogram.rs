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

//! Ordered bins and weighted statistics for HTSJDK metrics.
//! The copy constructor shares existing bins and copies the map structure.
#![allow(non_snake_case)]

use super::{JavaComparable, TupleElement};
use java_behavior::math;
use std::{cell::Cell, cmp::Ordering, collections::BTreeMap, fmt, rc::Rc};

/// Natural key order, object hash and optional numeric conversion. Implement
/// this trait for additional Java Comparable types used as histogram keys.
pub trait HistogramKey: Clone {
    fn histogramCompare(&self, other: &Self) -> i32;
    fn histogramHashCode(&self) -> i32;
    fn histogramText(&self) -> String;
    fn histogramNumber(&self) -> Option<f64> {
        None
    }
}

macro_rules! key {
    ($ty:ty, $v:ident => $number:expr) => {
        impl HistogramKey for $ty {
            fn histogramCompare(&self, other: &Self) -> i32 { self.javaCompareTo(other) }
            fn histogramHashCode(&self) -> i32 { self.javaHashCode() }
            fn histogramText(&self) -> String { self.to_string() }
            fn histogramNumber(&$v) -> Option<f64> { $number }
        }
    };
}
key!(i8, self => Some(*self as f64));
key!(i16, self => Some(*self as f64));
key!(i32, self => Some(*self as f64));
key!(i64, self => Some(*self as f64));
key!(String, self => None);
key!(&str, self => None);
key!(bool, self => None);

fn bits(value: f64) -> u64 {
    if value.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        value.to_bits()
    }
}
fn compare_numbers(a: f64, b: f64) -> Ordering {
    f64::from_bits(bits(a)).total_cmp(&f64::from_bits(bits(b)))
}
fn hash_double(value: f64) -> i32 {
    let v = bits(value);
    (v ^ (v >> 32)) as i32
}

use super::java17_decimal::{doubleToString, floatToString, writeDouble};

impl HistogramKey for f64 {
    fn histogramCompare(&self, other: &Self) -> i32 {
        compare_numbers(*self, *other) as i32
    }
    fn histogramHashCode(&self) -> i32 {
        hash_double(*self)
    }
    fn histogramText(&self) -> String {
        doubleToString(*self)
    }
    fn histogramNumber(&self) -> Option<f64> {
        Some(*self)
    }
}

impl HistogramKey for f32 {
    fn histogramCompare(&self, other: &Self) -> i32 {
        compare_numbers(f64::from(*self), f64::from(*other)) as i32
    }
    fn histogramHashCode(&self) -> i32 {
        if self.is_nan() {
            0x7fc0_0000
        } else {
            self.to_bits() as i32
        }
    }
    fn histogramText(&self) -> String {
        floatToString(*self)
    }
    fn histogramNumber(&self) -> Option<f64> {
        Some(f64::from(*self))
    }
}

/// An ordered histogram entry. Copies share the same mutable count.
#[derive(Clone, Debug)]
pub struct HistogramBin<K> {
    id: K,
    value: Rc<Cell<f64>>,
}

impl<K: HistogramKey> HistogramBin<K> {
    fn new(id: K) -> Self {
        Self {
            id,
            value: Rc::new(Cell::new(0.0)),
        }
    }
    pub fn getId(&self) -> &K {
        &self.id
    }
    pub fn getValue(&self) -> f64 {
        self.value.get()
    }
    pub fn getIdValue(&self) -> Result<f64, String> {
        self.id
            .histogramNumber()
            .ok_or_else(|| "getIdValue only supported for Histogram<? extends Number>".into())
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        let value = self.getValue();
        self.id
            .histogramHashCode()
            .wrapping_mul(31)
            .wrapping_add(if value == 0.0 { 0 } else { hash_double(value) })
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<K: HistogramKey> PartialEq for HistogramBin<K> {
    fn eq(&self, other: &Self) -> bool {
        self.id.histogramCompare(&other.id) == 0 && bits(self.getValue()) == bits(other.getValue())
    }
}
impl<K: HistogramKey> Eq for HistogramBin<K> {}
impl<K> fmt::Display for HistogramBin<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeDouble(f, self.value.get())
    }
}

type Compare<K> = dyn Fn(&K, &K) -> i32;
#[derive(Clone)]
struct Ordered<K> {
    id: K,
    cmp: Option<Rc<Compare<K>>>,
}
impl<K: HistogramKey> Ord for Ordered<K> {
    fn cmp(&self, rhs: &Self) -> Ordering {
        let result = match &self.cmp {
            Some(compare) => compare(&self.id, &rhs.id),
            None => self.id.histogramCompare(&rhs.id),
        };
        result.cmp(&0)
    }
}
impl<K: HistogramKey> PartialOrd for Ordered<K> {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> {
        Some(self.cmp(rhs))
    }
}
impl<K: HistogramKey> PartialEq for Ordered<K> {
    fn eq(&self, rhs: &Self) -> bool {
        self.cmp(rhs) == Ordering::Equal
    }
}
impl<K: HistogramKey> Eq for Ordered<K> {}

/// The supplied comparator orders all traversals, including median and tail
/// calculations. Functions requiring a numeric key return a diagnostic for a
/// nonnumeric bin. Counts may be fractional, negative or nonfinite.
#[derive(Clone)]
pub struct Histogram<K: HistogramKey> {
    bin_label: String,
    value_label: String,
    cmp: Option<Rc<Compare<K>>>,
    bins: BTreeMap<Ordered<K>, HistogramBin<K>>,
}
impl<K: HistogramKey> Default for Histogram<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: HistogramKey> Histogram<K> {
    pub fn new() -> Self {
        Self::withLabels("BIN", "VALUE")
    }
    pub fn withLabels(bin: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            bin_label: bin.into(),
            value_label: value.into(),
            cmp: None,
            bins: BTreeMap::new(),
        }
    }
    pub fn withComparator(cmp: impl Fn(&K, &K) -> i32 + 'static) -> Self {
        Self::withLabelsAndComparator("BIN", "VALUE", cmp)
    }
    pub fn withLabelsAndComparator(
        bin: impl Into<String>,
        value: impl Into<String>,
        cmp: impl Fn(&K, &K) -> i32 + 'static,
    ) -> Self {
        Self {
            cmp: Some(Rc::new(cmp)),
            ..Self::withLabels(bin, value)
        }
    }
    /// As with Java's TreeMap copy, incrementing an existing bin affects
    /// both histograms. Replacing or removing a bin affects only one.
    pub fn copyOf(input: &Self) -> Self {
        input.clone()
    }
    pub fn comparator(&self) -> Option<&Compare<K>> {
        self.cmp.as_deref()
    }
    fn ordered(&self, key: &K) -> Ordered<K> {
        Ordered {
            id: key.clone(),
            cmp: self.cmp.clone(),
        }
    }
    pub fn prefillBins(&mut self, ids: impl IntoIterator<Item = K>) {
        for id in ids {
            self.bins.insert(self.ordered(&id), HistogramBin::new(id));
        }
    }
    pub fn increment(&mut self, id: K) {
        self.incrementBy(id, 1.0);
    }
    pub fn incrementBy(&mut self, id: K, amount: f64) {
        let key = self.ordered(&id);
        let bin = self
            .bins
            .entry(key)
            .or_insert_with(|| HistogramBin::new(id));
        bin.value.set(bin.value.get() + amount);
    }
    pub fn getBinLabel(&self) -> &str {
        &self.bin_label
    }
    pub fn setBinLabel(&mut self, label: impl Into<String>) {
        self.bin_label = label.into();
    }
    pub fn getValueLabel(&self) -> &str {
        &self.value_label
    }
    pub fn setValueLabel(&mut self, label: impl Into<String>) {
        self.value_label = label.into();
    }
    pub fn get(&self, id: &K) -> Option<&HistogramBin<K>> {
        self.bins.get(&self.ordered(id))
    }
    pub fn containsKey(&self, id: &K) -> bool {
        self.get(id).is_some()
    }
    pub fn isEmpty(&self) -> bool {
        self.bins.is_empty()
    }
    pub fn size(&self) -> i32 {
        self.bins.len() as i32
    }
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &HistogramBin<K>> + ExactSizeIterator {
        self.bins.values()
    }
    pub fn keySet(&self) -> impl DoubleEndedIterator<Item = &K> + ExactSizeIterator {
        self.bins.keys().map(|k| &k.id)
    }
    /// Counterpart to removing the key through Java's mutable key-set view.
    pub fn remove(&mut self, id: &K) -> Option<HistogramBin<K>> {
        self.bins.remove(&self.ordered(id))
    }
    pub fn clear(&mut self) {
        self.bins.clear();
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        let map_hash = self.bins.iter().fold(0i32, |sum, (key, bin)| {
            sum.wrapping_add(key.id.histogramHashCode() ^ bin.hashCode())
        });
        [
            self.bin_label.javaHashCode(),
            self.value_label.javaHashCode(),
            map_hash,
        ]
        .into_iter()
        .fold(1i32, |h, x| h.wrapping_mul(31).wrapping_add(x))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }

    pub fn getMean(&self) -> Result<f64, String> {
        let (mut product, mut count) = (0.0, 0.0);
        for bin in self.values() {
            product += bin.getIdValue()? * bin.getValue();
            count += bin.getValue();
        }
        Ok(product / count)
    }

    pub fn getSum(&self) -> Result<f64, String> {
        let mut sum = 0.0;
        for bin in self.values() {
            sum += bin.getValue() * bin.getIdValue()?;
        }
        Ok(sum)
    }

    pub fn getSumOfValues(&self) -> f64 {
        self.values().fold(0.0, |sum, bin| sum + bin.getValue())
    }
    pub fn getCount(&self) -> f64 {
        self.getSumOfValues()
    }

    pub fn getStandardDeviation(&self) -> Result<f64, String> {
        let mean = self.getMean()?;
        let (mut count, mut total) = (0.0, 0.0);
        for bin in self.values() {
            let d = bin.getIdValue()? - mean;
            count += bin.getValue();
            total += bin.getValue() * (d * d);
        }
        Ok((total / (count - 1.0)).sqrt())
    }

    pub fn getMeanBinSize(&self) -> f64 {
        self.getSumOfValues() / f64::from(self.size())
    }

    pub fn getMedianBinSize(&self) -> f64 {
        if self.isEmpty() {
            return 0.0;
        }
        let mut counts: Vec<_> = self.values().map(HistogramBin::getValue).collect();
        counts.sort_by(|a, b| compare_numbers(*a, *b));
        let mid = counts.len() / 2;
        if counts.len() % 2 == 0 {
            (counts[mid] + counts[mid - 1]) / 2.0
        } else {
            counts[mid]
        }
    }

    pub fn getStandardDeviationBinSize(&self, mean: f64) -> f64 {
        let mut total = 0.0;
        for bin in self.values() {
            let d = bin.getValue() - mean;
            total += d * d;
        }
        (total / f64::from((self.size() - 1).max(1))).sqrt()
    }

    pub fn getPercentile(&self, percentile: f64) -> Result<f64, String> {
        if percentile <= 0.0 {
            return Err("Cannot query percentiles of 0 or below".into());
        }
        if percentile >= 1.0 {
            return Err("Cannot query percentiles of 1 or above".into());
        }
        if let Some(bin) = self.values().find(|b| b.getValue() < 0.0) {
            return Err(format!("Cannot calculate Percentile when negative counts are present in histogram. Bin {}={bin}", bin.id.histogramText()));
        }
        let total = self.getCount();
        if total == 0.0 {
            return Err("Cannot calculate percentiles when total is zero.".into());
        }
        let mut sum = 0.0;
        for bin in self.values() {
            sum += bin.getValue();
            if sum / total >= percentile {
                return bin.getIdValue();
            }
        }
        Err(format!(
            "UNPOSSIBLE! Could not find percentile: {}",
            doubleToString(percentile)
        ))
    }

    pub fn getCumulativeProbability(&self, value: f64) -> Result<f64, String> {
        let (mut count, mut total) = (0.0, 0.0);
        for bin in self.values() {
            if bin.getIdValue()? <= value {
                count += bin.getValue();
            }
            total += bin.getValue();
        }
        Ok(count / total)
    }

    pub fn getMedian(&self) -> Result<f64, String> {
        let count = self.getCount();
        if count == 0.0 {
            return Ok(0.0);
        }
        if count == 1.0 {
            return self.getMin();
        }
        let (low, high) = if count % 2.0 == 0.0 {
            (count / 2.0, count / 2.0 + 1.0)
        } else {
            let mid = (count / 2.0).ceil();
            (mid, mid)
        };
        let mut total = 0.0;
        let mut lower = None;
        for bin in self.values() {
            total += bin.getValue();
            if lower.is_none() && total >= low {
                lower = Some(bin.getIdValue()?);
            }
            if let Some(first) = lower {
                if total >= high {
                    return Ok((first + bin.getIdValue()?) / 2.0);
                }
            }
        }
        Err(
            "Cannot invoke \"java.lang.Double.doubleValue()\" because \"midLowValue\" is null"
                .into(),
        )
    }

    pub fn getMedianAbsoluteDeviation(&self) -> Result<f64, String> {
        let median = self.getMedian()?;
        let mut deviations = Histogram::new();
        for bin in self.values() {
            deviations.incrementBy((bin.getIdValue()? - median).abs(), bin.getValue());
        }
        deviations.getMedian()
    }

    pub fn estimateSdViaMad(&self) -> Result<f64, String> {
        Ok(1.4826 * self.getMedianAbsoluteDeviation()?)
    }

    fn mode_bin(&self) -> Option<&HistogramBin<K>> {
        self.values().reduce(|best, b| {
            if best.getValue() < b.getValue() {
                b
            } else {
                best
            }
        })
    }
    pub fn getMode(&self) -> Result<f64, String> {
        self.mode_bin().ok_or_else(|| "Cannot invoke \"htsjdk.samtools.util.Histogram$Bin.getIdValue()\" because the return value of \"htsjdk.samtools.util.Histogram.getModeBin()\" is null".to_owned())?.getIdValue()
    }
    pub fn getMin(&self) -> Result<f64, String> {
        self.values().next().ok_or_else(|| "Cannot invoke \"java.util.Map$Entry.getValue()\" because the return value of \"java.util.NavigableMap.firstEntry()\" is null".to_owned())?.getIdValue()
    }
    pub fn getMax(&self) -> Result<f64, String> {
        self.values().next_back().ok_or_else(|| "Cannot invoke \"java.util.Map$Entry.getValue()\" because the return value of \"java.util.NavigableMap.lastEntry()\" is null".to_owned())?.getIdValue()
    }
    pub fn getGeometricMean(&self) -> Result<f64, String> {
        let (mut total, mut count) = (0.0, 0.0);
        for bin in self.values() {
            total += bin.getValue() * math::log(bin.getIdValue()?);
            count += bin.getValue();
        }
        Ok(math::exp(total / count))
    }

    pub fn trimByTailLimit(&mut self, limit: i32) -> Result<(), String> {
        let Some(mode_bin) = self.mode_bin() else {
            return Ok(());
        };
        let mode = mode_bin.getIdValue()?;
        let minimum = mode_bin.getValue() / f64::from(limit);
        let mut last = None;
        let mut keep = 0;
        for bin in self.values() {
            let id = bin.getIdValue()?;
            if matches!(id.partial_cmp(&mode), None | Some(Ordering::Greater))
                && (last.is_some_and(|v| v != id - 1.0) || bin.getValue() < minimum)
            {
                break;
            }
            last = Some(id);
            keep += 1;
        }
        while self.bins.len() > keep {
            self.bins.pop_last();
        }
        Ok(())
    }

    /// Walk from the last key and stop at the first bin inside the width.
    pub fn trimByWidth(&mut self, width: i32) -> Result<(), String> {
        while let Some((key, _)) = self.bins.last_key_value() {
            let id = key
                .id
                .histogramNumber()
                .ok_or_else(|| "Key cannot be cast to java.lang.Number".to_owned())?;
            if id.partial_cmp(&f64::from(width)) != Some(Ordering::Greater) {
                break;
            }
            self.bins.pop_last();
        }
        Ok(())
    }

    /// Output uses natural ordering even when the source has a comparator.
    pub fn divideByHistogram(&self, divisor: &Self) -> Result<Self, String> {
        if self.size() != divisor.size() || !divisor.keySet().all(|k| self.containsKey(k)) {
            return Err("Attempting to divide Histograms with non-identical bins".into());
        }
        let mut result = Self::new();
        for (key, bin) in &self.bins {
            let other = divisor.get(&key.id).ok_or_else(|| {
                "Attempting to divide Histograms with non-identical bins".to_owned()
            })?;
            result.incrementBy(key.id.clone(), bin.getValue() / other.getValue());
        }
        Ok(result)
    }
    pub fn addHistogram(&mut self, add: &Self) {
        for (key, bin) in &add.bins {
            self.incrementBy(key.id.clone(), bin.getValue());
        }
    }
}

impl<K: HistogramKey> PartialEq for Histogram<K> {
    fn eq(&self, other: &Self) -> bool {
        self.bin_label == other.bin_label
            && self.value_label == other.value_label
            && self.size() == other.size()
            && other.bins.iter().all(|(k, v)| self.get(&k.id) == Some(v))
    }
}
impl<K: HistogramKey> Eq for Histogram<K> {}

impl<K: HistogramKey> fmt::Display for Histogram<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("{")?;
        for (i, (key, bin)) in self.bins.iter().enumerate() {
            if i != 0 {
                f.write_str(", ")?;
            }
            write!(f, "{}={bin}", key.id.histogramText())?;
        }
        f.write_str("}")
    }
}
