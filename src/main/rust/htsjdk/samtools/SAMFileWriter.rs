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

//! Common SAM writer contract and typed errors.
#![allow(non_snake_case)]

use super::{
    util::{IOUtil, ProgressLoggerInterface, RuntimeIOException, SortingError},
    BAMRecordError, SAMException, SAMFileHeader, SAMHeaderError, SAMRecord, SAMRecordError,
    SamFlagFieldError,
};
use std::{cell::RefCell, fmt, io, rc::Rc};

#[derive(Debug)]
pub enum SAMWriterError {
    /// ArrayBlockingQueue rejects nonpositive capacities without a message.
    InvalidAsyncQueueSize,
    Record(SAMRecordError),
    Header(SAMHeaderError),
    Flag(SamFlagFieldError),
    Binary(BAMRecordError),
    Sorting(SortingError),
    Io(io::Error),
}
impl SAMWriterError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::InvalidAsyncQueueSize => "java.lang.IllegalArgumentException",
            Self::Record(e) => e.className(),
            Self::Header(e) => e.className(),
            Self::Flag(e) => e.className(),
            Self::Binary(e) => e.className(),
            Self::Sorting(e) => e.className(),
            Self::Io(e) => e
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<SAMException>())
                .map_or(
                    "htsjdk.samtools.util.RuntimeIOException",
                    SAMException::getClassName,
                ),
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::InvalidAsyncQueueSize => None,
            Self::Binary(e) => e.getMessage(),
            Self::Sorting(e) => e.getMessage(),
            Self::Record(e) => e.getMessageOrNull().map(str::to_owned),
            _ => Some(self.to_string()),
        }
    }
}
impl fmt::Display for SAMWriterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAsyncQueueSize => f.write_str(self.className()),
            Self::Record(e) => fmt::Display::fmt(e, f),
            Self::Header(e) => fmt::Display::fmt(e, f),
            Self::Flag(e) => fmt::Display::fmt(e, f),
            Self::Binary(e) => fmt::Display::fmt(e, f),
            Self::Sorting(e) => fmt::Display::fmt(e, f),
            Self::Io(e)
                if e.get_ref().is_some_and(|inner| {
                    inner.is::<RuntimeIOException>() || inner.is::<SAMException>()
                }) =>
            {
                fmt::Display::fmt(e, f)
            }
            Self::Io(e) => write!(f, "java.io.IOException: {}", IOUtil::osReason(e)),
        }
    }
}
impl std::error::Error for SAMWriterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidAsyncQueueSize => None,
            Self::Record(e) => Some(e),
            Self::Header(e) => Some(e),
            Self::Flag(e) => Some(e),
            Self::Binary(e) => Some(e),
            Self::Sorting(e) => Some(e),
            Self::Io(e) => Some(e),
        }
    }
}
macro_rules! convert {
    ($($ty:ty => $name:ident),+)=>{
        $(impl From<$ty> for SAMWriterError {
            fn from(e:$ty)->Self {Self::$name(e)}
        })+
    };
}
convert!(SAMRecordError=>Record,SAMHeaderError=>Header,SamFlagFieldError=>Flag,
    BAMRecordError=>Binary,io::Error=>Io);
impl From<SortingError> for SAMWriterError {
    fn from(e: SortingError) -> Self {
        // Temporary BAM streams wrap record errors in io::Error. Restore
        // their public exception type when they cross the sorting boundary.
        let SortingError::RuntimeIOException(error) = e else {
            return Self::Sorting(e);
        };
        if !error
            .get_ref()
            .is_some_and(|inner| inner.is::<BAMRecordError>() || inner.is::<SAMRecordError>())
        {
            return Self::Sorting(SortingError::RuntimeIOException(error));
        }
        match error
            .into_inner()
            .expect("checked error payload")
            .downcast::<BAMRecordError>()
        {
            Ok(e) => Self::Binary(*e),
            Err(e) => Self::Record(
                *e.downcast::<SAMRecordError>()
                    .expect("checked record error"),
            ),
        }
    }
}

/// Ownership of a submitted alignment passes to the writer. Call close
/// explicitly to flush the final run and observe any I/O or sort failures.
pub trait SAMFileWriter {
    fn addAlignment(&mut self, alignment: SAMRecord) -> Result<(), SAMWriterError>;
    /// Add a record that the caller may still change. In HTSJDK a presorted
    /// CRAM writer converts a record only when its slice is complete. A change
    /// before that reaches the file, unlike with SAM and BAM.
    fn addAlignmentShared(
        &mut self,
        alignment: &Rc<RefCell<SAMRecord>>,
    ) -> Result<(), SAMWriterError> {
        let copy = alignment.borrow().clone();
        self.addAlignment(copy)
    }
    fn getFileHeader(&self) -> Option<&SAMFileHeader>;
    fn setProgressLogger(&mut self, progress: Option<Box<dyn ProgressLoggerInterface + Send>>);
    fn setSortOrderChecking(&mut self, _check: bool) -> Result<(), SAMWriterError> {
        Err(SAMRecordError::UnsupportedOperation(format!(
            "Operation not supported on {}",
            std::any::type_name::<Self>()
        ))
        .into())
    }
    /// Report a failed write of an earlier record that this writer has not noticed yet, because
    /// it prepares blocks on other threads. Ask for it before reporting an error of the input.
    #[doc(hidden)]
    fn settle(&mut self) -> Result<(), SAMWriterError> {
        Ok(())
    }
    fn close(&mut self) -> Result<(), SAMWriterError>;
}
