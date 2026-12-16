//! Per-record compression metadata. The input only needs three record
//! accessors, so callers can populate this from raw record fields as well.
#![allow(non_snake_case)]

pub trait CodecRecord {
    fn getCRAMFlags(&self) -> i32;
    fn getReadLength(&self) -> i32;
    fn getBAMFlags(&self) -> i32;
}

/// A projection in the order (CRAM flags, read length, BAM flags).
impl CodecRecord for (i32, i32, i32) {
    fn getCRAMFlags(&self) -> i32 {
        self.0
    }
    fn getReadLength(&self) -> i32 {
        self.1
    }
    fn getBAMFlags(&self) -> i32 {
        self.2
    }
}

#[derive(Default, Clone, Debug)]
pub struct CRAMCodecModelContext {
    quality_lengths: Option<Vec<i32>>,
    bam_flags: Option<Vec<i32>>,
}
impl CRAMCodecModelContext {
    pub fn new() -> Self {
        Self::default()
    }

    /// A record without the preserve-as-array flag contributes a zero.
    /// Keep the corresponding BAM flags in the same position.
    pub fn populateFromRecords<R: CodecRecord>(&mut self, records: &[R]) {
        const CF_QS_PRESERVED_AS_ARRAY: i32 = 1;
        let (lengths, flags) = records
            .iter()
            .map(|r| {
                let length = if r.getCRAMFlags() & CF_QS_PRESERVED_AS_ARRAY != 0 {
                    r.getReadLength()
                } else {
                    0
                };
                (length, r.getBAMFlags())
            })
            .unzip();
        self.quality_lengths = Some(lengths);
        self.bam_flags = Some(flags);
    }
    pub fn getQualityScoreLengths(&self) -> Option<&[i32]> {
        self.quality_lengths.as_deref()
    }
    pub fn getQualityScoreLengthsMut(&mut self) -> Option<&mut [i32]> {
        self.quality_lengths.as_deref_mut()
    }
    pub fn getBamFlags(&self) -> Option<&[i32]> {
        self.bam_flags.as_deref()
    }
    pub fn getBamFlagsMut(&mut self) -> Option<&mut [i32]> {
        self.bam_flags.as_deref_mut()
    }
    pub fn getNumRecords(&self) -> i32 {
        self.quality_lengths.as_ref().map_or(0, |v| v.len() as i32)
    }
}
