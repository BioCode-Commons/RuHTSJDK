//! Match the policy at the boundary of an entire expression.

use super::ExpressionError;

#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JexlMissingValueTreatment {
    #[default]
    TREAT_AS_MISMATCH,
    TREAT_AS_MATCH,
    THROW,
}

impl JexlMissingValueTreatment {
    #[allow(non_snake_case)]
    pub fn getMissingValueOrExplode(self) -> Result<bool, ExpressionError> {
        match self {
            Self::TREAT_AS_MISMATCH => Ok(false),
            Self::TREAT_AS_MATCH => Ok(true),
            Self::THROW => Err(ExpressionError::MissingValue),
        }
    }
}
