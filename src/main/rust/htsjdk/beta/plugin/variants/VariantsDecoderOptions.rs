//! Independently configurable channel transformers for variant and index data.
#![allow(non_snake_case)]

use super::super::{reads::ChannelTransformer, HtsDecoderOptions};

#[derive(Default)]
pub struct VariantsDecoderOptions {
    variants: Option<ChannelTransformer>,
    index: Option<ChannelTransformer>,
}
impl HtsDecoderOptions for VariantsDecoderOptions {}
impl VariantsDecoderOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn getVariantsChannelTransformer(&self) -> Option<&ChannelTransformer> {
        self.variants.as_ref()
    }
    pub fn setVariantsChannelTransformer(
        &mut self,
        transformer: Option<ChannelTransformer>,
    ) -> &mut Self {
        self.variants = transformer;
        self
    }
    pub fn getIndexChannelTransformer(&self) -> Option<&ChannelTransformer> {
        self.index.as_ref()
    }
    pub fn setIndexChannelTransformer(
        &mut self,
        transformer: Option<ChannelTransformer>,
    ) -> &mut Self {
        self.index = transformer;
        self
    }
}
