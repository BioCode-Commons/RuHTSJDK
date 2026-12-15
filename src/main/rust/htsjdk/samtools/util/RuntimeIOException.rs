/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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
//! Native error payload for HTSJDK stream failures, with optional message and cause.
#![allow(non_snake_case)]

use std::error::Error;
use std::fmt;

#[derive(Debug, Default)]
pub struct RuntimeIOException {
    message: Option<String>,
    cause: Option<Box<dyn Error + Send + Sync>>,
}

impl RuntimeIOException {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn withMessage(message: impl Into<String>) -> Self {
        Self {
            message: Some(message.into()),
            cause: None,
        }
    }

    pub fn withCause(cause: impl Error + Send + Sync + 'static) -> Self {
        Self::withMessageAndCause(cause.to_string(), cause)
    }

    pub fn withMessageAndCause(
        message: impl Into<String>,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self {
            message: Some(message.into()),
            cause: Some(Box::new(cause)),
        }
    }

    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.source()
    }
}

impl fmt::Display for RuntimeIOException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or("RuntimeIOException"))
    }
}

impl Error for RuntimeIOException {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause
            .as_deref()
            .map(|cause| cause as &(dyn Error + 'static))
    }
}
