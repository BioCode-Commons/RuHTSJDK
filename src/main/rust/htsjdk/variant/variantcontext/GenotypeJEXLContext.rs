//! Numeric projection of one sample at a variant site.

use super::{variant_context_utils::Field, ExpressionError, Genotype, VariantJEXLContext};

/// For this precomputed projection, exclude extended attributes and filters that shadow a site
/// lookup. The upstream FT check uses substring matching, so even `LowDP`
/// can shadow INFO/DP when a sample lacks FORMAT/DP. Use
/// `VariantContextUtils::matchRecord` for automatic resolution.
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

impl GenotypeJEXLContext {
    /// None means the name was not shadowed and site lookup should proceed.
    pub(super) fn record_value(
        genotype: &Genotype,
        field: Field,
    ) -> Option<Result<f64, ExpressionError>> {
        let key = field.name();
        match field {
            // GQ is a built-in even when getGQ returns the missing sentinel.
            Field::GQ => return Some(Ok(f64::from(genotype.getGQ()))),
            Field::DP if genotype.hasDP() => return Some(Ok(f64::from(genotype.getDP()))),
            // hasAnyAttribute("DP") ignores extended DP when FORMAT/DP is absent.
            Field::DP => {}
            Field::Pos | Field::Qual | Field::NAlleles => {
                if let Some(value) = genotype.getExtendedAttribute(key) {
                    return Some(VariantJEXLContext::numeric_attribute(field, &value));
                }
            }
        }
        // FT is a single filter string. Its contains() is a substring test,
        // unlike the exact set membership used by VariantJEXLContext.
        genotype
            .getFilters()
            .filter(|ft| ft.contains(key))
            .map(|_| Ok(1.0))
    }
}
