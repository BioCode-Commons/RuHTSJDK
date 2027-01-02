//! HTSJDK default settings.
#![allow(non_snake_case)]

use super::SamFlagField;
use std::{collections::BTreeMap, fmt, path::PathBuf};

pub struct Defaults;

/// Values in the sorted diagnostic view returned by allDefaults.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DefaultValue {
    Boolean(bool),
    Integer(i32),
    Text(String),
    File(Option<PathBuf>),
    Flag(SamFlagField),
}
impl fmt::Display for DefaultValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Boolean(value) => value.fmt(f),
            Self::Integer(value) => value.fmt(f),
            Self::Text(value) => f.write_str(value),
            Self::File(Some(path)) => path.display().fmt(f),
            Self::File(None) => f.write_str("null"),
            Self::Flag(value) => f.write_str(value.name()),
        }
    }
}
impl Defaults {
    pub const SAMJDK_PREFIX: &'static str = "samjdk.";
    pub const DISABLE_SNAPPY_PROPERTY_NAME: &'static str = "snappy.disable";
    pub const OPTIMISTIC_VCF_4_4_PROPERTY: &'static str = "optimistic_vcf_4_4";
    pub const CREATE_INDEX: bool = false;
    pub const CREATE_MD5: bool = false;
    pub const USE_ASYNC_IO_READ_FOR_SAMTOOLS: bool = false;
    pub const USE_ASYNC_IO_WRITE_FOR_SAMTOOLS: bool = false;
    pub const USE_ASYNC_IO_WRITE_FOR_TRIBBLE: bool = false;
    pub const COMPRESSION_LEVEL: i32 = 5;
    pub const BUFFER_SIZE: i32 = 128 * 1024;
    pub const NON_ZERO_BUFFER_SIZE: i32 = Self::BUFFER_SIZE;
    pub const DEFAULT_SAM_EXTENSION: &'static str = "bam";
    pub const DEFAULT_VCF_EXTENSION: &'static str = "vcf";
    pub const REFERENCE_FASTA: Option<PathBuf> = None;
    pub const USE_CRAM_REF_DOWNLOAD: bool = false;
    pub const EBI_REFERENCE_SERVICE_URL_MASK: &'static str =
        "https://www.ebi.ac.uk/ena/cram/md5/%s";
    pub const CUSTOM_READER_FACTORY: &'static str = "";
    pub const SAM_FLAG_FIELD_FORMAT: SamFlagField = SamFlagField::DECIMAL;
    pub const USE_LIBDEFLATE: bool = true;
    pub const DISABLE_SNAPPY_COMPRESSOR: bool = false;
    pub const OPTIMISTIC_VCF_4_4: bool = false;

    /// Report HTSJDK's diagnostic default map.
    pub fn allDefaults() -> BTreeMap<&'static str, DefaultValue> {
        use DefaultValue::{Boolean, File, Flag, Integer, Text};
        BTreeMap::from([
            ("CREATE_INDEX", Boolean(Self::CREATE_INDEX)),
            ("CREATE_MD5", Boolean(Self::CREATE_MD5)),
            (
                "USE_ASYNC_IO_READ_FOR_SAMTOOLS",
                Boolean(Self::USE_ASYNC_IO_READ_FOR_SAMTOOLS),
            ),
            (
                "USE_ASYNC_IO_WRITE_FOR_SAMTOOLS",
                Boolean(Self::USE_ASYNC_IO_WRITE_FOR_SAMTOOLS),
            ),
            (
                "USE_ASYNC_IO_WRITE_FOR_TRIBBLE",
                Boolean(Self::USE_ASYNC_IO_WRITE_FOR_TRIBBLE),
            ),
            ("COMPRESSION_LEVEL", Integer(Self::COMPRESSION_LEVEL)),
            ("BUFFER_SIZE", Integer(Self::BUFFER_SIZE)),
            ("NON_ZERO_BUFFER_SIZE", Integer(Self::NON_ZERO_BUFFER_SIZE)),
            ("REFERENCE_FASTA", File(Self::REFERENCE_FASTA)),
            (
                "USE_CRAM_REF_DOWNLOAD",
                Boolean(Self::USE_CRAM_REF_DOWNLOAD),
            ),
            (
                "EBI_REFERENCE_SERVICE_URL_MASK",
                Text(Self::EBI_REFERENCE_SERVICE_URL_MASK.to_owned()),
            ),
            (
                "CUSTOM_READER_FACTORY",
                Text(Self::CUSTOM_READER_FACTORY.to_owned()),
            ),
            ("SAM_FLAG_FIELD_FORMAT", Flag(Self::SAM_FLAG_FIELD_FORMAT)),
            ("USE_LIBDEFLATE", Boolean(Self::USE_LIBDEFLATE)),
            (
                "DISABLE_SNAPPY_COMPRESSOR",
                Boolean(Self::DISABLE_SNAPPY_COMPRESSOR),
            ),
        ])
    }
}
