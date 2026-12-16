//! Empty option type for the corresponding haploid-reference plugin.

#[derive(Clone, Copy, Debug, Default)]
pub struct HaploidReferenceDecoderOptions;

impl HaploidReferenceDecoderOptions {
    pub const fn new() -> Self {
        Self
    }
}

impl super::super::HtsDecoderOptions for HaploidReferenceDecoderOptions {}
