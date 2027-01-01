//! Legacy CRAM encoding parameters. The Java constructors log a warning for
//! each encoding and codec instance, including invalid codec configurations.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::cram::{io::ITF8, structure::EncodingID};
use std::{cell::Cell, fmt, io};

fn log_warning(class: &str, message: &str) {
    eprintln!("WARNING\t{class}\t{message}");
}
type WarningHandler = fn(&str, &str);
thread_local! {
    static WARN:Cell<WarningHandler>=const { Cell::new(log_warning) };
}
struct RestoreHandler(WarningHandler);
impl Drop for RestoreHandler {
    fn drop(&mut self) {
        WARN.set(self.0);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ExperimentalEncoding {
    id: EncodingID,
    pub(super) offset: i32,
    pub(super) m: i32,
}
impl ExperimentalEncoding {
    /// Override warnings for experimental codecs and encodings on this thread
    /// during the operation. The handler receives a class name and a message.
    pub(crate) fn withWarningHandler<T>(
        handler: fn(&str, &str),
        operation: impl FnOnce() -> T,
    ) -> T {
        let _restore = RestoreHandler(WARN.replace(handler));
        operation()
    }
    pub(super) fn warn(class: &str, kind: &str, subclass: &str) {
        let message=format!(
            "Using the experimental {kind} htsjdk.samtools.cram.encoding.core.experimental.{subclass} which is untested and scheduled for removal from the CRAM spec"
        );
        WARN.get()(class, &message);
    }
    pub(super) fn new(id: EncodingID, offset: i32, m: i32, subclass: &str) -> Self {
        Self::warn("ExperimentalEncoding", "encoding", subclass);
        Self { id, offset, m }
    }
    pub(super) fn parameters(mut data: &[u8]) -> io::Result<(i32, i32)> {
        let offset = ITF8::readUnsignedITF8Buffer(&mut data)?;
        let m = ITF8::readUnsignedITF8Buffer(&mut data)?;
        Ok((offset, m))
    }
    pub const fn id(&self) -> EncodingID {
        self.id
    }
    pub fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
        let mut data = Vec::with_capacity(2 * ITF8::MAX_BYTES as usize);
        ITF8::writeUnsignedITF8(self.offset, &mut data)?;
        ITF8::writeUnsignedITF8(self.m, &mut data)?;
        Ok(data)
    }
}
impl fmt::Display for ExperimentalEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Offset: {} m: {}", self.offset, self.m)
    }
}
