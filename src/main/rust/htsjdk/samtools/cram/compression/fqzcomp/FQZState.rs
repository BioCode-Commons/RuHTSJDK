//! Per-record state for FQZComp encoding and decoding.
#![allow(non_snake_case)]

#[derive(Clone, Debug)]
pub struct FQZState {
    context: i32,
    quality_context: i32,
    previous_quality: i32,
    delta: i32,
    bases: i32,
    selector: i32,
    selector_table: i32,
    record_length: i32,
    duplicate: bool,
    ordinal: i32,
    lengths: Vec<i32>,
    reverse: Vec<bool>,
}
impl Default for FQZState {
    fn default() -> Self {
        Self::new()
    }
}
impl FQZState {
    pub fn new() -> Self {
        // Initial array capacity specified by HTSJDK 5.0.0 DEFAULT_READS_PER_SLICE.
        let reads = 10_000;
        Self {
            context: 0,
            quality_context: 0,
            previous_quality: 0,
            delta: 0,
            bases: 0,
            selector: 0,
            selector_table: 0,
            record_length: 0,
            duplicate: false,
            ordinal: 0,
            lengths: vec![0; reads],
            reverse: vec![false; reads],
        }
    }
    pub const fn getContext(&self) -> i32 {
        self.context
    }
    pub fn setContext(&mut self, value: i32) {
        self.context = value;
    }
    pub const fn getQualityContext(&self) -> i32 {
        self.quality_context
    }
    pub fn setQualityContext(&mut self, value: i32) {
        self.quality_context = value;
    }
    pub const fn getPreviousQuality(&self) -> i32 {
        self.previous_quality
    }
    pub fn setPreviousQuality(&mut self, value: i32) {
        self.previous_quality = value;
    }
    pub const fn getDelta(&self) -> i32 {
        self.delta
    }
    pub fn setDelta(&mut self, value: i32) {
        self.delta = value;
    }
    pub const fn getBases(&self) -> i32 {
        self.bases
    }
    pub fn setBases(&mut self, value: i32) {
        self.bases = value;
    }
    pub const fn getSelector(&self) -> i32 {
        self.selector
    }
    pub fn setSelector(&mut self, value: i32) {
        self.selector = value;
    }
    pub const fn getSelectorTable(&self) -> i32 {
        self.selector_table
    }
    pub fn setSelectorTable(&mut self, value: i32) {
        self.selector_table = value;
    }
    pub const fn getRecordLength(&self) -> i32 {
        self.record_length
    }
    pub fn setRecordLength(&mut self, value: i32) {
        self.record_length = value;
    }
    pub const fn getIsDuplicate(&self) -> bool {
        self.duplicate
    }
    pub fn setIsDuplicate(&mut self, value: bool) {
        self.duplicate = value;
    }
    pub const fn getReadOrdinal(&self) -> i32 {
        self.ordinal
    }
    pub fn setReadOrdinal(&mut self, value: i32) {
        self.ordinal = value;
    }
    pub fn getQualityLengthArray(&self) -> &[i32] {
        &self.lengths
    }
    pub(crate) fn getQualityLengthArrayMut(&mut self) -> &mut [i32] {
        &mut self.lengths
    }
    pub fn getReverseArray(&self) -> &[bool] {
        &self.reverse
    }
    pub(crate) fn getReverseArrayMut(&mut self) -> &mut [bool] {
        &mut self.reverse
    }
    /// A single call doubles capacity at most once, even for a large jump.
    pub(crate) fn resizeArrays(&mut self, reads_seen: i32) {
        if i64::from(reads_seen) >= self.lengths.len() as i64 {
            let n = self.lengths.len() * 2;
            self.lengths.resize(n, 0);
            self.reverse.resize(n, false);
        }
    }
}
