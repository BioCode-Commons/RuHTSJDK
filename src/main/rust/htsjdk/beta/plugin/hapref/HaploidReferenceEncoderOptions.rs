//! Empty option type for the corresponding haploid-reference plugin.

#[derive(Clone, Copy, Debug, Default)]
pub struct HaploidReferenceEncoderOptions;

impl HaploidReferenceEncoderOptions {
    pub const fn new() -> Self {
        Self
    }
}

impl super::super::HtsEncoderOptions for HaploidReferenceEncoderOptions {}
