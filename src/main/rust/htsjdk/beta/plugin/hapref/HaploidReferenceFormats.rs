//! Format identifiers for haploid reference codecs.

#[derive(Clone, Copy, Debug, Default)]
pub struct HaploidReferenceFormats;

impl HaploidReferenceFormats {
    pub const FASTA: &'static str = "FASTA";

    pub const fn new() -> Self {
        Self
    }
}
