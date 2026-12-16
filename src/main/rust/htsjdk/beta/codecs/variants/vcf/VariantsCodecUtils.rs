//! Shared bundle validation and error conversion for VCF plugins.
#![allow(non_snake_case)]
use crate::htsjdk::{
    beta::io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType as Resource},
    samtools::util::RuntimeIOException,
    tribble::TribbleException,
    variant::{
        variantcontext::VariantContextError,
        vcf::{VCFCodecError, VCFEncoderError, VCFHeaderLineError},
    },
};
use std::io;

pub struct VariantsCodecUtils;
impl VariantsCodecUtils {
    pub fn bundleContainsIndex(inputBundle: &Bundle) -> bool {
        inputBundle.get(Resource::CT_VARIANTS_INDEX).is_some()
    }
    pub fn assertBundleContainsIndex(inputBundle: &Bundle) -> Result<(), Error> {
        if Self::bundleContainsIndex(inputBundle) {
            Ok(())
        } else {
            Err(Self::argument(format!(
                "To make index queries, an index resource must be provided in the resource bundle: {inputBundle}"
            )))
        }
    }
    pub(super) fn argument(message: impl Into<String>) -> Error {
        Error::new("java.lang.IllegalArgumentException", message)
    }
    pub(super) fn unsupported(message: impl Into<String>) -> Error {
        Error::new(
            "htsjdk.beta.exception.HtsjdkUnsupportedOperationException",
            message,
        )
    }
    pub(super) fn exception(message: impl Into<String>) -> Error {
        Error::new("htsjdk.beta.exception.HtsjdkException", message)
    }
    pub(super) fn convert(error: io::Error, message: impl Into<String>) -> Error {
        if let Some(cause) = error.get_ref() {
            if let Some(e) = cause.downcast_ref::<TribbleException>() {
                return Error::new(e.getClassName(), e.getMessage());
            }
            if let Some(e) = cause.downcast_ref::<RuntimeIOException>() {
                return Error::new(e.getClassName(), e.getMessage().unwrap_or_default());
            }
            if let Some(e) = cause.downcast_ref::<VCFHeaderLineError>() {
                return Error::new(e.className(), e.getMessage());
            }
            if let Some(e) = cause.downcast_ref::<VCFEncoderError>() {
                return Self::variant_error(e.className(), e.getMessage());
            }
            if let Some(e) = cause.downcast_ref::<VCFCodecError>() {
                return Self::variant_error(e.className(), e.getMessage());
            }
            if let Some(e) = cause.downcast_ref::<VariantContextError>() {
                return Self::variant_error(e.className(), e.getMessage());
            }
        }
        Error::io(message, error)
    }
    fn variant_error(class: &str, message: Option<&str>) -> Error {
        let class = match class {
            "java.lang.IllegalArgumentException" => "java.lang.IllegalArgumentException",
            "java.lang.IllegalStateException" => "java.lang.IllegalStateException",
            "java.lang.ClassCastException" => "java.lang.ClassCastException",
            "java.lang.NumberFormatException" => "java.lang.NumberFormatException",
            "java.lang.NullPointerException" => "java.lang.NullPointerException",
            "htsjdk.tribble.TribbleException$MalformedFeatureFile" => {
                "htsjdk.tribble.TribbleException$MalformedFeatureFile"
            }
            "htsjdk.tribble.TribbleException$InvalidHeader" => {
                "htsjdk.tribble.TribbleException$InvalidHeader"
            }
            "htsjdk.tribble.TribbleException$InternalCodecException" => {
                "htsjdk.tribble.TribbleException$InternalCodecException"
            }
            "htsjdk.tribble.TribbleException" => "htsjdk.tribble.TribbleException",
            _ => "htsjdk.beta.exception.HtsjdkException",
        };
        Error::new(class, message.unwrap_or_default())
    }
}
