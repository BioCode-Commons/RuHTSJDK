/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Tribble errors. The input source is mutable and independent of the cause.
#![allow(non_snake_case)]
use std::{error::Error, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TribbleExceptionKind {
    TribbleException,
    InvalidDecodeLine,
    InvalidHeader,
    InternalCodecException,
    UnableToCreateCorrectIndexType,
    FeatureFileDoesntExist,
    MalformedFeatureFile,
    UnableToReadIndexFile,
    CorruptedIndexFile,
    TabixReaderFailure,
}
#[derive(Debug)]
pub struct TribbleException {
    kind: TribbleExceptionKind,
    message: Option<String>,
    source_file: Option<String>,
    cause: Option<Box<dyn Error + Send + Sync>>,
}
impl TribbleException {
    pub fn new(msg: impl Into<String>) -> Self {
        Self {
            kind: TribbleExceptionKind::TribbleException,
            message: Some(msg.into()),
            source_file: None,
            cause: None,
        }
    }
    /// Construct an exception from its stored fields, including a nullable
    /// base message, source and cause. For formatted decode and header errors
    /// use the corresponding named constructors to add their message prefixes.
    pub fn fromOptionalFields(
        kind: TribbleExceptionKind,
        message: Option<&str>,
        source: Option<&str>,
        cause: Option<Box<dyn Error + Send + Sync>>,
    ) -> Self {
        Self {
            kind,
            message: message.map(str::to_owned),
            source_file: source.map(str::to_owned),
            cause,
        }
    }
    pub fn withMessageAndCause(
        message: impl Into<String>,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self::new(message).withCause(cause)
    }
    /// Attach the cause accepted by the corresponding Java constructor.
    pub fn withCause(mut self, cause: impl Error + Send + Sync + 'static) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }
    pub fn kind(&self) -> TribbleExceptionKind {
        self.kind
    }
    /// Nested Java exception classes have a dollar sign in their binary name.
    pub fn getClassName(&self) -> &'static str {
        use TribbleExceptionKind::*;
        match self.kind {
            TribbleException => "htsjdk.tribble.TribbleException",
            InvalidDecodeLine => "htsjdk.tribble.TribbleException$InvalidDecodeLine",
            InvalidHeader => "htsjdk.tribble.TribbleException$InvalidHeader",
            InternalCodecException => "htsjdk.tribble.TribbleException$InternalCodecException",
            UnableToCreateCorrectIndexType => {
                "htsjdk.tribble.TribbleException$UnableToCreateCorrectIndexType"
            }
            FeatureFileDoesntExist => "htsjdk.tribble.TribbleException$FeatureFileDoesntExist",
            MalformedFeatureFile => "htsjdk.tribble.TribbleException$MalformedFeatureFile",
            UnableToReadIndexFile => "htsjdk.tribble.TribbleException$UnableToReadIndexFile",
            CorruptedIndexFile => "htsjdk.tribble.TribbleException$CorruptedIndexFile",
            TabixReaderFailure => "htsjdk.tribble.TribbleException$TabixReaderFailure",
        }
    }
    /// The exception for an error that only kept its class and message, if it is one of these.
    pub(crate) fn of_class(class: &str, message: Option<&str>) -> Option<Self> {
        use TribbleExceptionKind::*;
        let kinds = [
            TribbleException,
            InvalidDecodeLine,
            InvalidHeader,
            InternalCodecException,
            UnableToCreateCorrectIndexType,
            FeatureFileDoesntExist,
            MalformedFeatureFile,
            UnableToReadIndexFile,
            CorruptedIndexFile,
            TabixReaderFailure,
        ];
        kinds
            .into_iter()
            .map(|kind| Self::fromOptionalFields(kind, message, None, None))
            .find(|e| e.getClassName() == class)
    }
    pub fn setSource(&mut self, source: Option<&str>) {
        self.source_file = source.map(str::to_owned);
    }
    /// String convenience form. Use `getMessageOption` to distinguish null
    /// from an explicitly empty message.
    pub fn getMessage(&self) -> String {
        self.getMessageOption().unwrap_or_default()
    }
    pub fn getMessageOption(&self) -> Option<String> {
        (self.message.is_some() || self.source_file.is_some()).then(|| self.to_string())
    }
    pub fn toString(&self) -> String {
        match self.getMessageOption() {
            Some(message) => format!("{}: {message}", self.getClassName()),
            None => self.getClassName().to_owned(),
        }
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.source()
    }
    fn typed(kind: TribbleExceptionKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            ..Self::new(message)
        }
    }
    pub fn invalidDecodeLine(message: &str, line: &str) -> Self {
        Self::typed(
            TribbleExceptionKind::InvalidDecodeLine,
            format!("{message}, line = {line}"),
        )
    }
    pub fn invalidDecodeLineNumber(message: &str, number: i32) -> Self {
        Self::typed(
            TribbleExceptionKind::InvalidDecodeLine,
            format!("{message}, at line number {number}"),
        )
    }
    pub fn invalidHeader(message: &str) -> Self {
        Self::typed(
            TribbleExceptionKind::InvalidHeader,
            format!("Your input file has a malformed header: {message}"),
        )
    }
    pub fn internalCodecException(message: impl Into<String>) -> Self {
        Self::typed(TribbleExceptionKind::InternalCodecException, message)
    }
    pub fn unableToCreateCorrectIndexType(message: impl Into<String>) -> Self {
        Self::typed(
            TribbleExceptionKind::UnableToCreateCorrectIndexType,
            message,
        )
    }
    pub fn unableToCreateCorrectIndexTypeWithCause(
        message: impl Into<String>,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self::unableToCreateCorrectIndexType(message).withCause(cause)
    }
    fn fromFile(kind: TribbleExceptionKind, message: impl Into<String>, file: &str) -> Self {
        let mut error = Self::typed(kind, message);
        error.setSource(Some(file));
        error
    }
    pub fn featureFileDoesntExist(message: impl Into<String>, file: &str) -> Self {
        Self::fromFile(TribbleExceptionKind::FeatureFileDoesntExist, message, file)
    }
    pub fn malformedFeatureFile(message: impl Into<String>, file: &str) -> Self {
        Self::fromFile(TribbleExceptionKind::MalformedFeatureFile, message, file)
    }
    pub fn malformedFeatureFileWithCause(
        message: impl Into<String>,
        file: &str,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self::malformedFeatureFile(message, file).withCause(cause)
    }
    pub fn unableToReadIndexFile(
        message: impl Into<String>,
        file: &str,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self::fromFile(TribbleExceptionKind::UnableToReadIndexFile, message, file).withCause(cause)
    }
    pub fn corruptedIndexFile(
        message: impl Into<String>,
        file: &str,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self::fromFile(TribbleExceptionKind::CorruptedIndexFile, message, file).withCause(cause)
    }
    pub fn tabixReaderFailure(message: impl Into<String>, file: &str) -> Self {
        Self::fromFile(TribbleExceptionKind::TabixReaderFailure, message, file)
    }
    pub fn tabixReaderFailureWithCause(
        message: impl Into<String>,
        file: &str,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self::tabixReaderFailure(message, file).withCause(cause)
    }
}
impl fmt::Display for TribbleException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message.as_deref().unwrap_or("null"))?;
        if let Some(file) = &self.source_file {
            write!(f, ", for input source: {file}")?;
        }
        Ok(())
    }
}
impl Error for TribbleException {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause.as_deref().map(|c| c as &(dyn Error + 'static))
    }
}
