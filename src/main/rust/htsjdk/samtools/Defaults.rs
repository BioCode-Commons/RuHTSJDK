//! HTSJDK default settings and explicit, application-scoped overrides.
//!
//! Use Defaults::fromProperties to parse the same samjdk.* names as Java
//! system properties. Parsing does not read the environment, set process
//! properties, load plug-ins or modify other readers.
#![allow(non_snake_case)]

use super::{
    util::{FormatUtil, Log},
    SamFlagField,
};
use std::{collections::BTreeMap, fmt, path::PathBuf};

pub struct Defaults;

/// An independent snapshot. Pass it to a consumer to apply overrides.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DefaultSettings {
    pub CREATE_INDEX: bool,
    pub CREATE_MD5: bool,
    pub USE_ASYNC_IO_READ_FOR_SAMTOOLS: bool,
    pub USE_ASYNC_IO_WRITE_FOR_SAMTOOLS: bool,
    pub USE_ASYNC_IO_WRITE_FOR_TRIBBLE: bool,
    pub COMPRESSION_LEVEL: i32,
    pub BUFFER_SIZE: i32,
    pub NON_ZERO_BUFFER_SIZE: i32,
    pub SAM_FLAG_FIELD_FORMAT: SamFlagField,
    pub DEFAULT_SAM_EXTENSION: String,
    pub DEFAULT_VCF_EXTENSION: String,
    pub OPTIMISTIC_VCF_4_4: bool,
    pub REFERENCE_FASTA: Option<PathBuf>,
    pub CUSTOM_READER_FACTORY: String,
    pub USE_CRAM_REF_DOWNLOAD: bool,
    pub EBI_REFERENCE_SERVICE_URL_MASK: String,
    pub USE_LIBDEFLATE: bool,
    pub DISABLE_SNAPPY_COMPRESSOR: bool,
}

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

    /// Parse only names with the samjdk. prefix. A boolean is true only
    /// for the case-insensitive string "true". Integer and enum values
    /// retain Java's strict parsing rules.
    pub fn fromProperties<K: AsRef<str>, V: AsRef<str>>(
        properties: impl IntoIterator<Item = (K, V)>,
    ) -> Result<DefaultSettings, String> {
        let properties = properties
            .into_iter()
            .filter_map(|(key, value)| {
                key.as_ref()
                    .strip_prefix(Self::SAMJDK_PREFIX)
                    .map(|k| (k.to_owned(), value.as_ref().to_owned()))
            })
            .collect::<BTreeMap<_, _>>();
        let get = |name: &str| Self::getStringProperty(&properties, name, None);
        let flag = |name: &str, default: bool| Self::getBooleanProperty(&properties, name, default);
        let compression =
            Self::getIntProperty(&properties, "compression_level", Self::COMPRESSION_LEVEL)?;
        let size = Self::getIntProperty(&properties, "buffer_size", Self::BUFFER_SIZE)?;
        let reference = Self::getFileProperty(&properties, "reference_fasta", None);
        let format = SamFlagField::valueOf(
            get("sam_flag_field_format").unwrap_or(Self::SAM_FLAG_FIELD_FORMAT.name()),
        )?;
        Ok(DefaultSettings {
            CREATE_INDEX: flag("create_index", Self::CREATE_INDEX),
            CREATE_MD5: flag("create_md5", Self::CREATE_MD5),
            USE_ASYNC_IO_READ_FOR_SAMTOOLS: flag(
                "use_async_io_read_samtools",
                Self::USE_ASYNC_IO_READ_FOR_SAMTOOLS,
            ),
            USE_ASYNC_IO_WRITE_FOR_SAMTOOLS: flag(
                "use_async_io_write_samtools",
                Self::USE_ASYNC_IO_WRITE_FOR_SAMTOOLS,
            ),
            USE_ASYNC_IO_WRITE_FOR_TRIBBLE: flag(
                "use_async_io_write_tribble",
                Self::USE_ASYNC_IO_WRITE_FOR_TRIBBLE,
            ),
            COMPRESSION_LEVEL: compression,
            BUFFER_SIZE: size,
            NON_ZERO_BUFFER_SIZE: if size == 0 {
                Self::NON_ZERO_BUFFER_SIZE
            } else {
                size
            },
            DEFAULT_SAM_EXTENSION: get("default_sam_type")
                .unwrap_or(Self::DEFAULT_SAM_EXTENSION)
                .to_owned(),
            DEFAULT_VCF_EXTENSION: get("default_vcf_type")
                .unwrap_or(Self::DEFAULT_VCF_EXTENSION)
                .to_owned(),
            REFERENCE_FASTA: reference,
            USE_CRAM_REF_DOWNLOAD: flag("use_cram_ref_download", Self::USE_CRAM_REF_DOWNLOAD),
            EBI_REFERENCE_SERVICE_URL_MASK: Self::EBI_REFERENCE_SERVICE_URL_MASK.to_owned(),
            CUSTOM_READER_FACTORY: get("custom_reader")
                .unwrap_or(Self::CUSTOM_READER_FACTORY)
                .to_owned(),
            SAM_FLAG_FIELD_FORMAT: format,
            USE_LIBDEFLATE: flag("use_libdeflate", Self::USE_LIBDEFLATE),
            DISABLE_SNAPPY_COMPRESSOR: flag(
                Self::DISABLE_SNAPPY_PROPERTY_NAME,
                Self::DISABLE_SNAPPY_COMPRESSOR,
            ),
            OPTIMISTIC_VCF_4_4: flag(Self::OPTIMISTIC_VCF_4_4_PROPERTY, Self::OPTIMISTIC_VCF_4_4),
        })
    }
    // The caller strips the samjdk. prefix when constructing the snapshot.
    fn getStringProperty<'a>(
        properties: &'a BTreeMap<String, String>,
        name: &str,
        default: Option<&'a str>,
    ) -> Option<&'a str> {
        properties.get(name).map(String::as_str).or(default)
    }

    fn hasProperty(properties: &BTreeMap<String, String>, name: &str) -> bool {
        properties.contains_key(name)
    }

    fn getBooleanProperty(
        properties: &BTreeMap<String, String>,
        name: &str,
        default: bool,
    ) -> bool {
        Self::getStringProperty(properties, name, None)
            .map_or(default, |v| v.eq_ignore_ascii_case("true"))
    }

    fn getIntProperty(
        properties: &BTreeMap<String, String>,
        name: &str,
        default: i32,
    ) -> Result<i32, String> {
        Self::getStringProperty(properties, name, None)
            .map_or(Ok(default), |v| FormatUtil::new().parseInt(v))
    }

    fn getFileProperty(
        properties: &BTreeMap<String, String>,
        name: &str,
        default: Option<&str>,
    ) -> Option<PathBuf> {
        if default.is_none() && !Self::hasProperty(properties, name) {
            return None;
        }
        let raw = Self::getStringProperty(properties, name, default)?;
        // java.io.File on Unix collapses repeated separators and drops a
        // trailing separator, while preserving literal "." and ".." segments.
        let mut text = raw.to_owned();
        #[cfg(unix)]
        {
            let mut slash = false;
            text.retain(|c| {
                let keep = c != '/' || !slash;
                slash = c == '/';
                keep
            });
            if text.len() > 1 && text.ends_with('/') {
                text.pop();
            }
        }
        let path = PathBuf::from(text);
        let log = Log::getInstance("htsjdk.samtools.Defaults");
        let absolute = if path.is_absolute() {
            path.clone()
        } else {
            std::env::current_dir()
                .map(|p| p.join(&path))
                .unwrap_or_else(|_| path.clone())
        };
        if path.exists() {
            log.info([format!(
                "Found file for property samjdk.{name}: {} ",
                absolute.display()
            )]);
        } else {
            log.warn([format!(
                "File property for samjdk.{name} has value {raw}. However file {} doesn't exist.",
                absolute.display()
            )]);
        }
        Some(path)
    }
    pub fn allDefaults() -> BTreeMap<&'static str, DefaultValue> {
        DefaultSettings::default().allDefaults()
    }
}
impl Default for DefaultSettings {
    fn default() -> Self {
        Defaults::fromProperties(std::iter::empty::<(&str, &str)>())
            .expect("valid built-in HTSJDK defaults")
    }
}
impl DefaultSettings {
    /// Report exactly HTSJDK's diagnostic subset. In particular, the file
    /// extensions and optimistic VCF flag are omitted from this view.
    pub fn allDefaults(&self) -> BTreeMap<&'static str, DefaultValue> {
        use DefaultValue::{Boolean, File, Flag, Integer, Text};
        BTreeMap::from([
            ("CREATE_INDEX", Boolean(self.CREATE_INDEX)),
            ("CREATE_MD5", Boolean(self.CREATE_MD5)),
            (
                "USE_ASYNC_IO_READ_FOR_SAMTOOLS",
                Boolean(self.USE_ASYNC_IO_READ_FOR_SAMTOOLS),
            ),
            (
                "USE_ASYNC_IO_WRITE_FOR_SAMTOOLS",
                Boolean(self.USE_ASYNC_IO_WRITE_FOR_SAMTOOLS),
            ),
            (
                "USE_ASYNC_IO_WRITE_FOR_TRIBBLE",
                Boolean(self.USE_ASYNC_IO_WRITE_FOR_TRIBBLE),
            ),
            ("COMPRESSION_LEVEL", Integer(self.COMPRESSION_LEVEL)),
            ("BUFFER_SIZE", Integer(self.BUFFER_SIZE)),
            ("NON_ZERO_BUFFER_SIZE", Integer(self.NON_ZERO_BUFFER_SIZE)),
            ("REFERENCE_FASTA", File(self.REFERENCE_FASTA.clone())),
            ("USE_CRAM_REF_DOWNLOAD", Boolean(self.USE_CRAM_REF_DOWNLOAD)),
            (
                "EBI_REFERENCE_SERVICE_URL_MASK",
                Text(self.EBI_REFERENCE_SERVICE_URL_MASK.clone()),
            ),
            (
                "CUSTOM_READER_FACTORY",
                Text(self.CUSTOM_READER_FACTORY.clone()),
            ),
            ("SAM_FLAG_FIELD_FORMAT", Flag(self.SAM_FLAG_FIELD_FORMAT)),
            ("USE_LIBDEFLATE", Boolean(self.USE_LIBDEFLATE)),
            (
                "DISABLE_SNAPPY_COMPRESSOR",
                Boolean(self.DISABLE_SNAPPY_COMPRESSOR),
            ),
        ])
    }
}
