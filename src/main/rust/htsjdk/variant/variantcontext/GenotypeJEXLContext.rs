#![allow(non_snake_case)]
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

impl GenotypeJEXLContext {
    pub fn forRecord<'a>(
        site: &'a super::VariantContext,
        sample: &'a Genotype,
    ) -> super::JexlRecordContext<'a> {
        super::JexlRecordContext {
            site,
            sample: Some(sample),
        }
    }

    // The outer option distinguishes a missing name (fall back to the site)
    // from a present attribute whose null value hides the site.
    pub(super) fn getNamed<'a>(
        sample: &'a Genotype,
        name: &str,
    ) -> Option<Option<super::JexlRecordValue<'a>>> {
        use super::{JexlRecordContext as C, JexlRecordValue as V, VariantAttribute as A};
        Some(Some(match name {
            "g" => V::Sample(sample),
            "GT" => V::Attribute(A::String(sample.getGenotypeString())),
            "isHom" => C::flag(sample.isHom()),
            "isHomRef" => C::flag(sample.isHomRef()),
            "isHet" => C::flag(sample.isHet()),
            "isHomVar" => C::flag(sample.isHomVar()),
            "isCalled" => C::flag(sample.isCalled()),
            "isNoCall" => C::flag(sample.isNoCall()),
            "isMixed" => C::flag(sample.isMixed()),
            "isAvailable" => C::flag(sample.isAvailable()),
            "isPassFT" => C::flag(!sample.isFiltered()),
            "FT" => V::Attribute(A::String(sample.getFilters().unwrap_or("PASS").into())),
            "GQ" => V::Attribute(A::Integer(sample.getGQ())),
            _ if sample.hasAnyAttribute(name) => match sample.getAnyAttribute(name) {
                None | Some(A::Null) => return Some(None),
                Some(value) => V::Attribute(value),
            },
            _ if sample.getFilters().is_some_and(|ft| ft.contains(name)) => C::flag(true),
            _ => return None,
        }))
    }
}
