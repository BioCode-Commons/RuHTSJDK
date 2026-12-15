//! Format identifiers for aligned read codecs.

#[derive(Clone, Copy, Debug, Default)]
pub struct ReadsFormats;

impl ReadsFormats {
    pub const SAM: &'static str = "SAM";
    pub const BAM: &'static str = "BAM";
    pub const CRAM: &'static str = "CRAM";
    pub const HTSGET_BAM: &'static str = "HTSGET_BAM";

    pub const fn new() -> Self {
        Self
    }
}
