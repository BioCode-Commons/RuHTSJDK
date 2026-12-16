//! Lazy matching over a fixed set of compiled expressions at one record.

use super::{
    ExpressionError, GenotypeJEXLContext, JexlMissingValueTreatment, JexlVCMatchExp,
    VariantContextUtils, VariantJEXLContext,
};

/// The borrowed views tie the cache to one site and optional sample.
pub struct JEXLMap<'a> {
    expressions: &'a [JexlVCMatchExp],
    site: &'a VariantJEXLContext,
    genotype: Option<&'a GenotypeJEXLContext>,
    policy: JexlMissingValueTreatment,
    cache: Vec<Option<bool>>,
}

impl<'a> JEXLMap<'a> {
    pub fn new(
        expressions: &'a [JexlVCMatchExp],
        site: &'a VariantJEXLContext,
        genotype: Option<&'a GenotypeJEXLContext>,
        policy: JexlMissingValueTreatment,
    ) -> Self {
        Self {
            expressions,
            site,
            genotype,
            policy,
            cache: vec![None; expressions.len()],
        }
    }

    /// Return None for an unknown name. Cache each successful decision, including false.
    pub fn get(&mut self, name: &str) -> Result<Option<bool>, ExpressionError> {
        let Some(i) = self.expressions.iter().position(|e| e.name() == name) else {
            return Ok(None);
        };
        self.evaluate(i).map(Some)
    }

    /// Evaluate pending expressions in the order of the compiled slice.
    pub fn values(&mut self) -> Result<Vec<bool>, ExpressionError> {
        (0..self.expressions.len())
            .map(|i| self.evaluate(i))
            .collect()
    }

    fn evaluate(&mut self, i: usize) -> Result<bool, ExpressionError> {
        if let Some(value) = self.cache[i] {
            return Ok(value);
        }
        let value = VariantContextUtils::r#match(
            self.site,
            self.genotype,
            &self.expressions[i],
            self.policy,
        )?;
        self.cache[i] = Some(value);
        Ok(value)
    }
}
