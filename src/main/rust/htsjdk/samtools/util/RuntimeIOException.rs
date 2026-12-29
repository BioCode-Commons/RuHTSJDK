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
super::super::sam_exception::native_exception!(RuntimeIOException);

/// Marks an IOException of HTSJDK itself or of a stream class of Java, as
/// opposed to one of the operating system or of another decoder.
#[derive(Debug)]
pub(crate) struct CheckedMessage {
    class: &'static str,
    message: Option<String>,
}
#[allow(non_snake_case)]
impl CheckedMessage {
    pub(crate) fn getClassName(&self) -> &'static str {
        self.class
    }
    pub(crate) fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
}
impl std::fmt::Display for CheckedMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message.as_deref().unwrap_or(self.class))
    }
}
impl std::error::Error for CheckedMessage {}

impl RuntimeIOException {
    pub(crate) fn checked(kind: std::io::ErrorKind, message: String) -> std::io::Error {
        Self::checked_of(kind, "java.io.IOException", Some(message))
    }
    /// The same for a subclass of IOException.
    pub(crate) fn checked_of(
        kind: std::io::ErrorKind,
        class: &'static str,
        message: Option<String>,
    ) -> std::io::Error {
        std::io::Error::new(kind, CheckedMessage { class, message })
    }
    /// An IOException, which `InputStream.available()` callers may ignore.
    pub(crate) fn is_checked(e: &std::io::Error) -> bool {
        e.raw_os_error().is_some() || e.get_ref().is_some_and(|c| c.is::<CheckedMessage>())
    }
    /// The effect of `catch (IOException e) { throw new RuntimeIOException(e) }`.
    pub(crate) fn rethrow(e: std::io::Error) -> std::io::Error {
        if e.get_ref().is_some_and(|c| c.is::<CheckedMessage>()) {
            return std::io::Error::new(e.kind(), Self::withCause(e));
        }
        e
    }
}
