//! Optional htsget error and message fields. Missing envelopes follow the
//! error-response API's IllegalStateException wrapping behavior.
#![allow(non_snake_case)]
use super::{
    htsget_response::{opt_string, parse_object},
    HtsgetMalformedResponseException, HtsgetResponseError,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HtsgetErrorResponse {
    error: Option<String>,
    message: Option<String>,
}
impl HtsgetErrorResponse {
    pub fn new(error: Option<&str>, message: Option<&str>) -> Self {
        Self {
            error: error.map(str::to_owned),
            message: message.map(str::to_owned),
        }
    }
    pub fn getError(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
    pub fn parse(raw: &str) -> Result<Self, HtsgetResponseError> {
        let root = parse_object(raw)?;
        let htsget = root
            .get("htsget")
            .and_then(|v| v.as_object())
            .ok_or_else(|| {
                HtsgetResponseError::IllegalState(HtsgetMalformedResponseException::withMessage(
                    "No htsget key found in response",
                ))
            })?;
        Ok(Self {
            error: opt_string(htsget, "error"),
            message: opt_string(htsget, "message"),
        })
    }
}
