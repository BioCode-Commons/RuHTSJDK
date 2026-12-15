//! Supported and default CRAM format versions in HTSJDK 5.0.0.
#![allow(non_snake_case, non_upper_case_globals)]

use super::CRAMVersion;

#[derive(Clone, Copy, Debug, Default)]
pub struct CramVersions;

impl CramVersions {
    pub const CRAM_v2_1: CRAMVersion = CRAMVersion::new(2, 1);
    pub const CRAM_v3: CRAMVersion = CRAMVersion::new(3, 0);
    pub const CRAM_v3_1: CRAMVersion = CRAMVersion::new(3, 1);
    pub const DEFAULT_CRAM_VERSION: CRAMVersion = Self::CRAM_v3_1;
    pub(crate) const supportedCRAMVersions: [CRAMVersion; 3] =
        [Self::CRAM_v2_1, Self::CRAM_v3, Self::CRAM_v3_1];

    pub const fn new() -> Self {
        Self
    }

    pub fn isSupportedVersion<'a>(candidate: impl Into<Option<&'a CRAMVersion>>) -> bool {
        candidate
            .into()
            .is_some_and(|v| Self::supportedCRAMVersions.contains(v))
    }
}
