//! Format identifiers for variant codecs.

#[derive(Clone, Copy, Debug, Default)]
pub struct VariantsFormats;

impl VariantsFormats {
    pub const VCF: &'static str = "VCF";
    pub const BCF: &'static str = "BCF";

    pub const fn new() -> Self {
        Self
    }
}
