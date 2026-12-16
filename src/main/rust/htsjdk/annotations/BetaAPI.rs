//! Beta API. This item is available for evaluation and may change or be removed without a deprecation warning.
//!
//! The source annotation has no run-time instances. Use the notice macro on
//! the corresponding Rust item or module to preserve its status in rustdoc.

/// The declaration of the upstream source-only marker.
pub enum BetaAPI {}

impl BetaAPI {
    pub const RETENTION: &'static str = "SOURCE";
    pub const DOCUMENTED: bool = true;
    pub const INHERITED: bool = true;
    pub const TARGETS: [&'static str; 7] = [
        "CONSTRUCTOR",
        "FIELD",
        "LOCAL_VARIABLE",
        "METHOD",
        "PACKAGE",
        "PARAMETER",
        "TYPE",
    ];
}

/// Expand to a documentation string in a `#[doc = ...]` attribute.
/// This adds no field, run-time check, or change to a function signature.
#[macro_export]
macro_rules! beta_api_notice {
    () => { "Beta API. This item is available for evaluation and may change or be removed without a deprecation warning." };
}
