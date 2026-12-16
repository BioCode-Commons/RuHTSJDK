//! Metadata shared by the concrete bundle resources.
#![allow(non_snake_case)]
use super::bundle_resource::Result;
use crate::htsjdk::{samtools::util::TupleElement, utils::ValidationUtils};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BundleResourceBase {
    display_name: String,
    content_type: String,
    format: Option<String>,
}
impl BundleResourceBase {
    pub fn new(display_name: &str, content_type: &str, format: Option<&str>) -> Result<Self> {
        Self::fromNullable(Some(display_name), Some(content_type), format)
    }
    pub fn fromNullable(
        display_name: Option<&str>,
        content_type: Option<&str>,
        format: Option<&str>,
    ) -> Result<Self> {
        let display_name = ValidationUtils::nonEmptyNamed(display_name, "display name")?;
        let content_type = ValidationUtils::nonEmptyNamed(content_type, "content type")?;
        Ok(Self {
            display_name: display_name.into(),
            content_type: content_type.into(),
            format: format.map(str::to_owned),
        })
    }
    pub fn getDisplayName(&self) -> &str {
        &self.display_name
    }
    pub fn getContentType(&self) -> &str {
        &self.content_type
    }
    pub fn getFileFormat(&self) -> Option<&str> {
        self.format.as_deref()
    }
    pub fn describe(&self, class: &str) -> String {
        format!(
            "{class} ({}): {}/{}",
            self.display_name,
            self.content_type,
            self.getFileFormat().unwrap_or("NONE")
        )
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        self.display_name
            .javaHashCode()
            .wrapping_mul(31)
            .wrapping_add(self.content_type.javaHashCode())
            .wrapping_mul(31)
            .wrapping_add(self.format.javaHashCode())
    }
}
