//! Numeric projection of one sample at a variant site.

use super::variant_context_utils::Field;

/// Exclude extended attributes and genotype filters that would shadow a site
/// lookup. The upstream FT check uses substring matching, so even `LowDP`
/// can shadow INFO/DP when a sample lacks FORMAT/DP.
#[derive(Clone, Copy, Debug)]
pub struct GenotypeJEXLContext {
    /// A missing sample DP falls through to site DP.
    pub dp: Option<i32>,
    /// A missing sample GQ is the dedicated getGQ() sentinel, -1.
    pub gq: Option<i32>,
}

impl GenotypeJEXLContext {
    pub(super) fn get(&self, field: Field) -> Option<i32> {
        match field {
            Field::DP => self.dp,
            Field::GQ => Some(self.gq.unwrap_or(-1)),
            _ => None,
        }
    }
}
