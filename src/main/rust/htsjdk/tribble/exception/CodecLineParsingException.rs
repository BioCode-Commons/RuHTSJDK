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

//! A codec failed while parsing an input line. Tribble's runtime exceptions
//! retain a nullable detail message and a separately accessible cause.
#![allow(non_snake_case)]

macro_rules! tribble_runtime_exception {
    ($name:ident) => {
        #[derive(Debug, Default)]
        pub struct $name($crate::htsjdk::samtools::SAMException);

        impl $name {
            pub fn new() -> Self {
                Self::default()
            }
            pub fn withMessage(message: impl Into<String>) -> Self {
                Self($crate::htsjdk::samtools::SAMException::withMessage(message))
            }
            pub fn withCause(cause: impl std::error::Error + Send + Sync + 'static) -> Self {
                Self::withOptionalCause(Some(Box::new(cause)))
            }
            pub(crate) fn withOptionalCause(
                cause: Option<Box<dyn std::error::Error + Send + Sync>>,
            ) -> Self {
                // A cause-only constructor copies Throwable.toString(), including
                // the class name when the supplied cause has no detail message.
                let detail = cause.as_deref().and_then(|e| {
                    if let Some(inner) = e.downcast_ref::<super::CodecLineParsingException>() {
                        Some(inner.toString())
                    } else {
                        e.downcast_ref::<super::UnsortedFileException>()
                            .map(|inner| inner.toString())
                    }
                });
                if let Some(message) = detail {
                    Self::withOptionalMessageAndCause(Some(&message), cause)
                } else {
                    Self($crate::htsjdk::samtools::SAMException::withOptionalCause(
                        cause,
                    ))
                }
            }
            pub fn withMessageAndCause(
                message: impl Into<String>,
                cause: impl std::error::Error + Send + Sync + 'static,
            ) -> Self {
                Self($crate::htsjdk::samtools::SAMException::withMessageAndCause(
                    message, cause,
                ))
            }
            pub(crate) fn withOptionalMessageAndCause(
                message: Option<&str>,
                cause: Option<Box<dyn std::error::Error + Send + Sync>>,
            ) -> Self {
                Self(
                    $crate::htsjdk::samtools::SAMException::withOptionalMessageAndCause(
                        message, cause,
                    ),
                )
            }
            pub fn getClassName(&self) -> &'static str {
                concat!("htsjdk.tribble.exception.", stringify!($name))
            }
            pub fn getMessage(&self) -> Option<&str> {
                self.0.getMessage()
            }
            pub fn getCause(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.0.getCause()
            }
            pub fn toString(&self) -> String {
                match self.getMessage() {
                    Some(message) => format!("{}: {message}", self.getClassName()),
                    None => self.getClassName().to_owned(),
                }
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.getMessage().unwrap_or(stringify!($name)))
            }
        }
        impl std::error::Error for $name {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.getCause()
            }
        }
    };
}
pub(super) use tribble_runtime_exception;
tribble_runtime_exception!(CodecLineParsingException);
