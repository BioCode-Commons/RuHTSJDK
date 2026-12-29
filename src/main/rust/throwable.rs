//! The Java view of an error: class, message and cause.
//!
//! The error types of this crate keep the name of the Java exception apart from
//! its message, and their `Display` prints the message only. A caller that has
//! nothing but a `dyn Error` finds both here:
//!
//! ```
//! use ruhtsjdk::{htsjdk::samtools::SAMException, throwable::throwable};
//! let error: Box<dyn std::error::Error> = SAMException::withMessage("broken").into();
//! let thrown = throwable(error.as_ref()).unwrap();
//! assert_eq!(thrown.className(), "htsjdk.samtools.SAMException");
//! assert_eq!(thrown.toString(), "htsjdk.samtools.SAMException: broken");
//! ```
#![allow(non_snake_case)]
use crate::htsjdk::{beta, io as paths, samtools, tribble, utils, variant};
use std::{error::Error, io};

/// `java.lang.Throwable`, as far as it can be observed.
pub trait Throwable: Error {
    /// The binary class name.
    fn className(&self) -> &'static str;
    /// None for a null message.
    fn getMessage(&self) -> Option<String>;
    fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.source()
    }
    /// The class, and the message if there is one.
    fn toString(&self) -> String {
        match self.getMessage() {
            Some(message) => format!("{}: {message}", self.className()),
            None => self.className().to_owned(),
        }
    }
}

/// Whether a class is a `java.lang.Error`, which `catch (Exception e)` lets pass.
pub(crate) fn is_error(class: &str) -> bool {
    class.starts_with("java.lang.") && class.ends_with("Error")
}

/// The exception behind an error, or None if its type has no Java class. An
/// `io::Error` stands for the exception that it carries.
pub fn throwable<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a dyn Throwable> {
    if let Some(e) = error.downcast_ref::<io::Error>() {
        return throwable(e.get_ref()?);
    }
    // A codec can throw anything while a sort reads its files back. Only an
    // IOException becomes a RuntimeIOException there.
    if let Some(samtools::util::SortingError::RuntimeIOException(e)) = error.downcast_ref() {
        if !is_io_exception(e) {
            return throwable(e);
        }
    }
    LOOKUPS.iter().find_map(|lookup| lookup(error))
}

/// Whether an error stands for a java.io.IOException, as `catch` would see it. An
/// error without a class comes from the system or from a decoder, so it does.
pub(crate) fn is_io_exception(error: &io::Error) -> bool {
    throwable(error).is_none_or(|e| match e.className() {
        "java.io.UncheckedIOException"
        | "java.util.zip.DataFormatException"
        | "java.net.URISyntaxException" => false,
        "java.nio.file.FileSystemException"
        | "java.nio.file.NoSuchFileException"
        | "java.nio.file.AccessDeniedException"
        | "java.nio.channels.ClosedChannelException"
        | "java.nio.charset.CharacterCodingException"
        | "java.nio.charset.MalformedInputException" => true,
        class => ["java.io.", "java.util.zip.", "java.net."]
            .iter()
            .any(|package| class.starts_with(package)),
    })
}

/// The return types of the `getMessage` methods.
trait Message {
    fn text(self) -> Option<String>;
}
impl Message for &str {
    fn text(self) -> Option<String> {
        Some(self.to_owned())
    }
}
impl Message for String {
    fn text(self) -> Option<String> {
        Some(self)
    }
}
impl Message for Option<&str> {
    fn text(self) -> Option<String> {
        self.map(str::to_owned)
    }
}
impl Message for Option<String> {
    fn text(self) -> Option<String> {
        self
    }
}

type Lookup = for<'a> fn(&'a (dyn Error + 'static)) -> Option<&'a dyn Throwable>;

macro_rules! throwables {
    ($($error:ty: $class:ident, $message:ident;)*) => {
        $(impl Throwable for $error {
            fn className(&self) -> &'static str {
                <$error>::$class(self)
            }
            fn getMessage(&self) -> Option<String> {
                <$error>::$message(self).text()
            }
        })*
        const LOOKUPS: &[Lookup] = &[
            $(|error| error.downcast_ref::<$error>().map(|e| e as &dyn Throwable),)*
        ];
    };
}

throwables! {
    beta::codecs::reads::cram::CRAMOptionsError: className, getMessage;
    beta::exception::HtsjdkException: getClassName, getMessage;
    beta::io::bundle::BundleResourceError: className, getMessage;
    beta::plugin::interval::HtsIntervalError: className, getMessage;
    beta::plugin::interval::HtsQueryError: className, getMessage;
    paths::HtsPathError: className, getMessage;
    paths::WriterError: className, getMessage;
    samtools::BAMFileReaderError: className, getMessage;
    samtools::BAMIndexError: className, getMessage;
    samtools::BAMRecordError: className, getMessage;
    samtools::BAMStreamWriterError: className, getMessage;
    samtools::BinIteratorError: class_ref, message_ref;
    samtools::DuplicateSetIteratorError: className, getMessage;
    samtools::FileTruncatedException: getClassName, getMessage;
    samtools::PairInfoMapError: className, getMessage;
    samtools::SAMAttributeError: className, getMessageOrNull;
    samtools::SAMTestError: className, getMessage;
    samtools::SanityCheckFailedException: getClassName, getMessage;
    samtools::SAMException: getClassName, getMessage;
    samtools::SAMFormatException: getClassName, getMessage;
    samtools::SAMHeaderError: className, getMessage;
    samtools::SAMLineError: className, getMessage;
    samtools::SAMRecordError: className, getMessageOrNull;
    samtools::SAMRecordSetError: className, getMessage;
    samtools::SAMTagCodecError: className, getMessage;
    samtools::SAMUtilsError: className, getMessageOrNull;
    samtools::SAMWriterError: className, getMessage;
    samtools::SamFileValidationFailure: className, getMessage;
    samtools::SamFlagFieldError: className, getMessage;
    samtools::SamMergeError: className, getMessage;
    samtools::SamPairError: className, getMessageOrNull;
    samtools::SamReaderError: className, getMessage;
    samtools::SamReaderFactoryError: className, getMessage;
    samtools::cram::CRAMException: getClassName, getMessage;
    samtools::cram::r#ref::GaveUpException: getClassName, getMessage;
    samtools::cram::structure::ReadTagError: className, getMessage;
    samtools::filter::FilteringIteratorError: className, getMessage;
    samtools::filter::ScriptException: getClassName, getMessage;
    samtools::liftover::ChainError: className, getMessage;
    samtools::reference::FastaReferenceWriterError: className, getMessage;
    samtools::reference::SamLocusAndReferenceError: className, getMessage;
    samtools::seekablestream::SeekableFactoryError: className, getMessage;
    samtools::util::CheckedMessage: getClassName, getMessage;
    samtools::util::DataFormatException: getClassName, getMessage;
    samtools::util::HttpError: className, getMessage;
    samtools::util::IOUtilError: className, getMessage;
    samtools::util::InvalidDateException: getClassName, getMessage;
    samtools::util::IteratorError: className, getMessage;
    samtools::util::LocusIteratorError: className, getMessage;
    samtools::util::MergingIteratorError: className, getMessage;
    samtools::util::ProcessFailure: className, getMessage;
    samtools::util::RuntimeEOFException: getClassName, getMessage;
    samtools::util::RuntimeIOException: getClassName, getMessage;
    samtools::util::RuntimeScriptException: getClassName, getMessage;
    samtools::util::SAMRecordPrefetchError: className, getMessage;
    samtools::util::SequenceListsDifferException: getClassName, getMessage;
    samtools::util::SequenceUtilError: className, getMessageOrNull;
    samtools::util::SortingError: className, getMessage;
    samtools::util::TestUtilError: className, getMessage;
    samtools::util::htsget::HtsgetMalformedResponseException: getClassName, getMessage;
    samtools::util::htsget::HtsgetRequestError: className, getMessage;
    samtools::util::htsget::HtsgetResponseError: className, getMessage;
    tribble::TribbleException: getClassName, getMessage;
    tribble::util::popgen::HardyWeinbergError: getClassName, getMessage;
    utils::ValidationError: className, getMessage;
    variant::bcf2::BCF2Error: className, getMessage;
    variant::utils::BinomialCoefficientError: className, getMessage;
    variant::utils::GeneralUtilsError: className, getMessage;
    variant::variantcontext::AlleleError: className, getMessage;
    variant::variantcontext::CommonInfoError: className, getMessage;
    variant::variantcontext::GenotypeError: className, getMessage;
    variant::variantcontext::GenotypeLikelihoodsError: className, getMessage;
    variant::variantcontext::GenotypesContextError: className, getMessage;
    variant::variantcontext::VariantContextError: className, getMessage;
    variant::vcf::VCFCodecError: className, getMessage;
    variant::vcf::VCFEncoderError: className, getMessage;
    variant::vcf::VCFHeaderLineError: className, getMessage;
    variant::vcf::VCFHeaderVersionError: getClassName, getMessage;
    variant::vcf::VCFUtilsError: className, getMessage;
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    fn scan(dir: &Path, listed: &str, missing: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, listed, missing);
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            // Every inherent impl with one of the two methods, from its first line to the next
            // line that closes a block at the margin.
            for block in text.split("\nimpl ").skip(1) {
                let block = &block[..block.find("\n}").unwrap_or(block.len())];
                let (name, body) = block.split_once(" {").unwrap_or_default();
                let class = body.contains("fn className(") || body.contains("fn getClassName(");
                if !class || !text.contains(&format!("Error for {name} {{")) {
                    continue;
                }
                let alias = text.lines().find_map(|l| {
                    l.strip_prefix("use ")?
                        .strip_suffix(&format!(" as {name};"))
                });
                let name = alias.unwrap_or(name);
                if !listed.contains(&format!("::{name}: ")) {
                    missing.push(name.to_owned());
                }
            }
        }
    }

    #[test]
    fn every_error_with_a_java_class_is_listed() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main/rust");
        let listed = fs::read_to_string(source.join("throwable.rs")).unwrap();
        let mut missing = Vec::new();
        scan(&source.join("htsjdk"), &listed, &mut missing);
        assert_eq!(missing, Vec::<String>::new());
    }
}
