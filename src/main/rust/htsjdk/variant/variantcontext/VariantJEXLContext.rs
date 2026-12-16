/*
 * Copyright (c) 2012 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Projection of the numeric site fields used by the initial expression profile.

use super::{
    variant_context_utils::Field, ExpressionError, Genotype, GenotypeJEXLContext, VariantAttribute,
    VariantContext,
};

/// Read fields from the input variant at the point the caller evaluates filters.
/// Resolve header types before projecting INFO values. Only absent values use None.
/// VariantFiltration's allele-specific split creates a fresh record. Project
/// its trimmed position, absent INFO fields and missing QUAL sentinel (-10)
/// without carrying over genotypes or fields from the original record.
#[derive(Clone, Copy, Debug)]
pub struct VariantJEXLContext {
    pub pos: i32,
    /// Preserve the upstream value of -10.0 * log10PError, even for missing QUAL.
    pub qual: f64,
    pub n_alleles: i32,
    pub dp: Option<i32>,
    pub gq: Option<i32>,
}

impl VariantJEXLContext {
    pub(super) fn get(
        &self,
        genotype: Option<&GenotypeJEXLContext>,
        field: Field,
    ) -> Result<f64, ExpressionError> {
        if let Some(value) = genotype.and_then(|g| g.get(field)) {
            return Ok(f64::from(value));
        }
        match field {
            Field::Pos => Ok(f64::from(self.pos)),
            Field::Qual if self.qual.is_finite() => Ok(self.qual),
            Field::Qual => Err(ExpressionError::NonFiniteQual),
            Field::NAlleles => Ok(f64::from(self.n_alleles)),
            Field::DP => self.dp.map(f64::from).ok_or(ExpressionError::MissingValue),
            Field::GQ => self.gq.map(f64::from).ok_or(ExpressionError::MissingValue),
        }
    }
}

impl VariantJEXLContext {
    pub(super) fn record_value(
        site: &VariantContext,
        genotype: Option<&Genotype>,
        field: Field,
    ) -> Result<f64, ExpressionError> {
        if let Some(value) = genotype.and_then(|g| GenotypeJEXLContext::record_value(g, field)) {
            return value;
        }
        match field {
            Field::Pos => Ok(f64::from(site.getStart())),
            Field::Qual => {
                let value = -10.0 * site.getLog10PError();
                if value.is_finite() {
                    Ok(value)
                } else {
                    Err(ExpressionError::NonFiniteQual)
                }
            }
            Field::NAlleles => Ok(f64::from(site.getNAlleles())),
            Field::DP | Field::GQ => {
                let key = field.name();
                if let Some(value) = site.getAttribute(key) {
                    Self::numeric_attribute(field, value)
                } else if site.getFilters().contains(key) {
                    // VariantJEXLContext.true_string is the numeric string "1".
                    Ok(1.0)
                } else {
                    Err(ExpressionError::MissingValue)
                }
            }
        }
    }

    pub(super) fn numeric_attribute(
        field: Field,
        value: &VariantAttribute,
    ) -> Result<f64, ExpressionError> {
        let number = match value {
            VariantAttribute::Integer(n) => Some(*n),
            // Text VCF INFO fields can remain undecoded until a later pass.
            VariantAttribute::String(s) => s.parse::<i32>().ok(),
            // JexlContext.has(key) tests get(key) != null.
            VariantAttribute::Null => return Err(ExpressionError::MissingValue),
            _ => None,
        };
        number
            .map(f64::from)
            .ok_or(ExpressionError::UnsupportedValue {
                field: field.name(),
            })
    }
}
