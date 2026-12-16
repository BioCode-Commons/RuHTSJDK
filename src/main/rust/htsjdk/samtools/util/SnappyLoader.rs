/*
 * The MIT License
 *
 * Copyright (c) 2011 The Broad Institute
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

//! Optional Xerial-compatible Snappy stream wrappers. The Cargo feature
//! selects codec availability. A settings snapshot supplies the equivalent
//! of the samjdk.snappy.disable system property for a particular loader.
#![allow(non_snake_case)]

use super::{
    super::{DefaultSettings, Defaults, SAMException},
    SnappyInputStream, SnappyLoaderInternal, SnappyOutputStream,
};
use std::io::{self, Read, Write};

#[derive(Clone, Copy, Debug)]
pub struct SnappyLoader {
    available: bool,
    property_disabled: bool,
}

impl Default for SnappyLoader {
    fn default() -> Self {
        Self::new()
    }
}
impl SnappyLoader {
    pub fn new() -> Self {
        Self::withDisabled(Defaults::DISABLE_SNAPPY_COMPRESSOR)
    }
    /// The boolean constructor controls probing. The exception message still
    /// comes from the property, independently of this constructor argument.
    pub fn withDisabled(disable_snappy: bool) -> Self {
        Self::configured(disable_snappy, Defaults::DISABLE_SNAPPY_COMPRESSOR)
    }
    pub fn withSettings(settings: &DefaultSettings) -> Self {
        let disabled = settings.DISABLE_SNAPPY_COMPRESSOR;
        Self::configured(disabled, disabled)
    }
    fn configured(disabled: bool, property_disabled: bool) -> Self {
        Self {
            available: !disabled && SnappyLoaderInternal::tryToLoadSnappy(),
            property_disabled,
        }
    }
    pub fn isSnappyAvailable(&self) -> bool {
        self.available
    }
    pub fn wrapInputStream<R: Read>(&self, input: R) -> Result<SnappyInputStream<R>, SAMException> {
        self.wrap(input, SnappyLoaderInternal::getInputStreamWrapper())
    }
    pub fn wrapOutputStream<W: Write>(
        &self,
        output: W,
    ) -> Result<SnappyOutputStream<W>, SAMException> {
        self.wrap(output, SnappyLoaderInternal::getOutputStreamWrapper())
    }
    fn wrap<T, U>(
        &self,
        stream: T,
        wrapper: impl FnOnce(T) -> io::Result<U>,
    ) -> Result<U, SAMException> {
        if !self.available {
            let message = if self.property_disabled {
                format!("Cannot wrap stream with snappy compressor because snappy was disabled via the {} system property.",Defaults::DISABLE_SNAPPY_PROPERTY_NAME)
            } else {
                "Cannot wrap stream with snappy compressor because we could not load the snappy library.".to_owned()
            };
            return Err(SAMException::withMessage(message));
        }
        wrapper(stream)
            .map_err(|e| SAMException::withMessageAndCause("Error wrapping stream with snappy", e))
    }
}
