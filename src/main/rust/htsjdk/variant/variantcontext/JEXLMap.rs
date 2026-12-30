//! Lazy numeric matching with an independent cache for each site or sample.
//! Java keys are compiled expression objects. The name-based convenience API
//! looks up the first registered rule with that name.
#![allow(non_snake_case)]

use super::{
    ExpressionError, Genotype, GenotypeJEXLContext, JexlMissingValueTreatment, JexlVCMatchExp,
    SharedVariantContext, VariantContext, VariantContextUtils, VariantJEXLContext,
};

enum Scope<'a> {
    Projected(&'a VariantJEXLContext, Option<&'a GenotypeJEXLContext>),
    Record(Option<&'a VariantContext>, Option<&'a Genotype>),
    Shared(&'a SharedVariantContext, Option<&'a Genotype>),
}

/// A cache borrows the original expression objects so two separately compiled
/// rules with identical names and sources remain distinct keys. Enumeration
/// follows registration order. Java HashMap iteration depends on JVM identity
/// hashes and may visit a different failing rule first during `values()`.
pub struct JEXLMap<'a> {
    entries: Vec<(&'a JexlVCMatchExp, Option<bool>)>,
    scope: Scope<'a>,
    policy: JexlMissingValueTreatment,
}

impl<'a> JEXLMap<'a> {
    pub const DEFAULT_MISSING_VALUE_TREATMENT: JexlMissingValueTreatment =
        JexlMissingValueTreatment::TREAT_AS_MISMATCH;

    pub fn new(
        expressions: &'a [JexlVCMatchExp],
        site: &'a VariantJEXLContext,
        genotype: Option<&'a GenotypeJEXLContext>,
        policy: JexlMissingValueTreatment,
    ) -> Self {
        Self::create(expressions, Scope::Projected(site, genotype), policy)
    }

    /// Evaluate against the real variant and optional genotype, using the
    /// same lookup precedence as `VariantContextUtils::matchRecord`. A null
    /// site selects Java's empty context even when a genotype is supplied.
    pub fn forRecord(
        expressions: &'a [JexlVCMatchExp],
        site: impl Into<Option<&'a VariantContext>>,
        genotype: Option<&'a Genotype>,
        policy: JexlMissingValueTreatment,
    ) -> Self {
        Self::create(expressions, Scope::Record(site.into(), genotype), policy)
    }

    /// Retain a live view of the INFO and FILTER collections shared by a builder.
    /// Each pending expression sees the record at the time of its first lookup.
    /// A completed decision stays cached across edits until explicitly cleared
    /// with [Self::put]. An evaluation error leaves the expression pending.
    /// A missing site uses the same empty context as [Self::forRecord].
    pub fn forSharedRecord(
        expressions: &'a [JexlVCMatchExp],
        site: impl Into<Option<&'a SharedVariantContext>>,
        genotype: Option<&'a Genotype>,
        policy: JexlMissingValueTreatment,
    ) -> Self {
        let scope = match site.into() {
            Some(record) => Scope::Shared(record, genotype),
            None => Scope::Record(None, genotype),
        };
        Self::create(expressions, scope, policy)
    }

    fn create(
        expressions: &'a [JexlVCMatchExp],
        scope: Scope<'a>,
        policy: JexlMissingValueTreatment,
    ) -> Self {
        Self {
            entries: Self::initializeMap(expressions),
            scope,
            policy,
        }
    }

    fn initializeMap(expressions: &'a [JexlVCMatchExp]) -> Vec<(&'a JexlVCMatchExp, Option<bool>)> {
        expressions.iter().map(|exp| (exp, None)).collect()
    }

    /// Unknown names return None without creating a rule.
    pub fn get(&mut self, name: &str) -> Result<Option<bool>, ExpressionError> {
        let Some(i) = self.entries.iter().position(|(exp, _)| exp.name() == name) else {
            return Ok(None);
        };
        self.evaluate(i).map(Some)
    }

    /// Java get(Object). Evaluate a previously unregistered expression before
    /// inserting it. A thrown evaluation leaves the map unchanged.
    pub fn getExpression(
        &mut self,
        key: impl Into<Option<&'a JexlVCMatchExp>>,
    ) -> Result<bool, ExpressionError> {
        let exp = key.into().ok_or(ExpressionError::NullKey)?;
        if let Some(i) = self.position(exp) {
            return self.evaluate(i);
        }
        let result = self.evaluateExpression(exp)?;
        self.entries.push((exp, Some(result)));
        Ok(result)
    }

    fn position(&self, key: &JexlVCMatchExp) -> Option<usize> {
        self.entries
            .iter()
            .position(|(exp, _)| std::ptr::eq(*exp, key))
    }

    pub fn containsKey(&self, key: &JexlVCMatchExp) -> bool {
        self.position(key).is_some()
    }

    /// A read-only view in native registration order.
    pub fn keySet(&self) -> impl ExactSizeIterator<Item = &'a JexlVCMatchExp> + '_ {
        self.entries.iter().map(|&(exp, _)| exp)
    }

    pub fn size(&self) -> i32 {
        self.entries.len() as i32
    }

    pub fn isEmpty(&self) -> bool {
        self.entries.is_empty()
    }

    /// None is a registered rule whose value must be computed on next use.
    pub fn put(&mut self, key: &'a JexlVCMatchExp, value: impl Into<Option<bool>>) -> Option<bool> {
        if let Some(i) = self.position(key) {
            std::mem::replace(&mut self.entries[i].1, value.into())
        } else {
            self.entries.push((key, value.into()));
            None
        }
    }

    pub fn putAll(
        &mut self,
        entries: impl IntoIterator<Item = (&'a JexlVCMatchExp, Option<bool>)>,
    ) {
        for (key, value) in entries {
            self.put(key, value);
        }
    }

    /// Compute pending entries, preserving cached results on a later error.
    pub fn values(&mut self) -> Result<Vec<bool>, ExpressionError> {
        (0..self.entries.len()).map(|i| self.evaluate(i)).collect()
    }

    fn evaluate(&mut self, i: usize) -> Result<bool, ExpressionError> {
        if let Some(value) = self.entries[i].1 {
            return Ok(value);
        }
        let value = self.evaluateExpression(self.entries[i].0)?;
        self.entries[i].1 = Some(value);
        Ok(value)
    }

    fn createContext<'b>(
        site: Option<&'b VariantContext>,
        genotype: Option<&'b Genotype>,
    ) -> Option<super::JexlRecordContext<'b>> {
        site.map(|site| match genotype {
            Some(sample) => GenotypeJEXLContext::forRecord(site, sample),
            None => VariantJEXLContext::forRecord(site),
        })
    }

    fn evaluateExpression(&self, expression: &JexlVCMatchExp) -> Result<bool, ExpressionError> {
        let snapshot;
        let context = match self.scope {
            Scope::Projected(site, genotype) => {
                return VariantContextUtils::r#match(site, genotype, expression, self.policy);
            }
            Scope::Record(site, genotype) => Self::createContext(site, genotype),
            Scope::Shared(site, genotype) => {
                snapshot = site.snapshot();
                Self::createContext(Some(&snapshot), genotype)
            }
        };
        match context {
            Some(c) => VariantContextUtils::matchRecord(c.site, c.sample, expression, self.policy),
            None => self.policy.getMissingValueOrExplode(),
        }
    }

    pub fn containsValue(&self, _value: Option<bool>) -> Result<bool, ExpressionError> {
        Err(ExpressionError::UnsupportedMapOperation("containsValue"))
    }

    pub fn remove(&mut self, _key: &JexlVCMatchExp) -> Result<Option<bool>, ExpressionError> {
        Err(ExpressionError::UnsupportedMapOperation("remove"))
    }

    pub fn entrySet(&self) -> Result<(), ExpressionError> {
        Err(ExpressionError::UnsupportedMapOperation("entrySet"))
    }

    pub fn clear(&mut self) -> Result<(), ExpressionError> {
        Err(ExpressionError::UnsupportedMapOperation("clear"))
    }
}
