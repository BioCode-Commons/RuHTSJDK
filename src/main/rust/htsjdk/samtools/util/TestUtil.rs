/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! Temporary directories and native serialization round trips for consumers
//! of HTSJDK's production TestUtil. Call recursiveDelete explicitly or hold
//! a DeleteOnExitPathHook shutdown guard for application-level cleanup.
//! The serialization helper checks native codecs in memory. Its intermediate
//! bytes have no Java serialization or persistent file-format contract.
#![allow(non_snake_case)]
use super::super::SAMException;
use super::{IOUtil, IOUtilError};
use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub enum TestUtilError {
    Utility(IOUtilError),
    Sam(SAMException),
}
impl TestUtilError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Utility(e) => e.className(),
            Self::Sam(e) => e.getClassName(),
        }
    }
    pub fn getMessage(&self) -> Option<&str> {
        match self {
            Self::Utility(e) => Some(e.getMessage()),
            Self::Sam(e) => e.getMessage(),
        }
    }
    fn failed(message: impl Into<String>) -> Self {
        Self::Sam(SAMException::withMessage(message))
    }
}
impl fmt::Display for TestUtilError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.className()))
    }
}
impl std::error::Error for TestUtilError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Utility(e) => Some(e),
            Self::Sam(e) => e.getCause(),
        }
    }
}
/// An in-memory codec for an owned value. Additional public types can
/// implement this trait or pass their existing codec as a pair of closures.
pub trait TestSerialization: Sized {
    fn serializeForTest(&self) -> io::Result<Vec<u8>>;
    fn deserializeForTest(bytes: &[u8]) -> io::Result<Self>;
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid serialized value")
}
impl TestSerialization for String {
    fn serializeForTest(&self) -> io::Result<Vec<u8>> {
        Ok(self.as_bytes().to_owned())
    }
    fn deserializeForTest(bytes: &[u8]) -> io::Result<Self> {
        String::from_utf8(bytes.to_owned())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}
impl TestSerialization for Vec<u8> {
    fn serializeForTest(&self) -> io::Result<Vec<u8>> {
        Ok(self.clone())
    }
    fn deserializeForTest(bytes: &[u8]) -> io::Result<Self> {
        Ok(bytes.to_owned())
    }
}
impl<T: TestSerialization> TestSerialization for Option<T> {
    fn serializeForTest(&self) -> io::Result<Vec<u8>> {
        match self {
            None => Ok(vec![0]),
            Some(value) => {
                let mut data = vec![1];
                data.extend(value.serializeForTest()?);
                Ok(data)
            }
        }
    }
    fn deserializeForTest(bytes: &[u8]) -> io::Result<Self> {
        match bytes {
            [0] => Ok(None),
            [1, more @ ..] => T::deserializeForTest(more).map(Some),
            _ => Err(invalid()),
        }
    }
}
macro_rules! numbers{
    ($($ty:ty),*)=>{$(impl TestSerialization for $ty{
        fn serializeForTest(&self)->io::Result<Vec<u8>>{Ok(self.to_be_bytes().to_vec())}
        fn deserializeForTest(bytes:&[u8])->io::Result<Self>{
            Ok(Self::from_be_bytes(bytes.try_into().map_err(|_|invalid())?))
        }
    })*};
}
numbers!(i8, i16, i32, i64, u16, u32, u64, f32, f64);

pub struct TestUtil;
impl TestUtil {
    pub const RANDOM_SEED: i32 = 42;
    pub const BASE_URL_FOR_HTTP_TESTS: &'static str =
        "https://personal.broadinstitute.org/picard/testdata/";
    pub fn getTempDirectory<'a>(
        prefix: &str,
        suffix: impl Into<Option<&'a str>>,
    ) -> Result<PathBuf, TestUtilError> {
        // IOUtil uses create-new semantics, validates the prefix and registers
        // the private name for non-recursive orderly shutdown cleanup.
        let dir = std::env::temp_dir();
        let path =
            IOUtil::newTempFileWithSpaceProvider(prefix, suffix.into(), &[dir], 0, |_| Ok(0))
                .map_err(|e| {
                    if e.className() == "java.lang.IllegalArgumentException"
                        && prefix.encode_utf16().count() < 3
                        || e.className() == "java.lang.IllegalStateException"
                    {
                        TestUtilError::Utility(e)
                    } else {
                        TestUtilError::Sam(SAMException::withMessageAndCause(
                            "Failed to create temporary file.",
                            e,
                        ))
                    }
                })?
                .ok_or_else(|| TestUtilError::failed("Failed to create temporary file."))?;
        fs::remove_file(&path).map_err(|_| {
            TestUtilError::failed(format!("Failed to delete file: {}", path.display()))
        })?;
        let mut create = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            create.mode(0o700);
        }
        create.create(&path).map_err(|_| {
            TestUtilError::failed(format!("Failed to make directory: {}", path.display()))
        })?;
        Ok(path)
    }
    #[deprecated(note = "Use getTempDirectory")]
    pub fn getTempDirecory<'a>(
        prefix: &str,
        suffix: impl Into<Option<&'a str>>,
    ) -> Result<PathBuf, TestUtilError> {
        Self::getTempDirectory(prefix, suffix)
    }
    pub fn serializeAndDeserialize<T: TestSerialization>(input: &T) -> io::Result<T> {
        Self::serializeAndDeserializeWith(input, T::serializeForTest, T::deserializeForTest)
    }
    pub(crate) fn serializeAndDeserializeWith<T>(
        input: &T,
        encode: impl FnOnce(&T) -> io::Result<Vec<u8>>,
        decode: impl FnOnce(&[u8]) -> io::Result<T>,
    ) -> io::Result<T> {
        let bytes = encode(input)?;
        decode(&bytes)
    }
    #[deprecated(note = "Use IOUtil::recursiveDelete to observe failures")]
    pub fn recursiveDelete(directory: impl AsRef<Path>) {
        let _ = IOUtil::recursiveDelete(directory);
    }
}
