//! Empty option type for the corresponding haploid-reference plugin.

#[derive(Clone, Copy, Debug, Default)]
pub struct HapRefDecoderOptions;

impl HapRefDecoderOptions {
    pub const fn new() -> Self {
        Self
    }
}

impl super::super::HtsDecoderOptions for HapRefDecoderOptions {}
