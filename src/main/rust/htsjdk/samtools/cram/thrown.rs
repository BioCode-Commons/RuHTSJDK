//! The exceptions that Java's library and HTSJDK throw below a CRAM reader or writer.
//!
//! The codecs return an `io::Error` like any other reader. In Java such an exception passes every
//! `catch (IOException e)` and ends a command with its own class, so the error has to carry it. The
//! `kind` says what happened to a caller in this crate, as for an error without a class.
use crate::htsjdk::samtools::SAMException;
use std::io::{Error, ErrorKind};

fn with(kind: ErrorKind, class: &'static str, message: impl Into<String>) -> Error {
    Error::new(kind, SAMException::withClassName(class, message))
}
fn bare(kind: ErrorKind, class: &'static str) -> Error {
    Error::new(kind, SAMException::classOnly(class))
}

/// A read behind the end of a `ByteBuffer`. It has no message.
pub(crate) fn underflow(kind: ErrorKind) -> Error {
    bare(kind, "java.nio.BufferUnderflowException")
}
/// A write behind the end of a `ByteBuffer`. It has no message.
pub(crate) fn overflow(kind: ErrorKind) -> Error {
    bare(kind, "java.nio.BufferOverflowException")
}
/// An absolute index outside a `ByteBuffer`. It has no message.
pub(crate) fn index(kind: ErrorKind) -> Error {
    bare(kind, "java.lang.IndexOutOfBoundsException")
}
/// A range outside the array of a checksum. It has no message.
pub(crate) fn array_range(kind: ErrorKind) -> Error {
    bare(kind, "java.lang.ArrayIndexOutOfBoundsException")
}
pub(crate) fn array_index(kind: ErrorKind, message: impl Into<String>) -> Error {
    with(kind, "java.lang.ArrayIndexOutOfBoundsException", message)
}
/// An index outside a list.
pub(crate) fn list_index(kind: ErrorKind, message: impl Into<String>) -> Error {
    with(kind, "java.lang.IndexOutOfBoundsException", message)
}
/// The message is the length.
pub(crate) fn negative_size(kind: ErrorKind, length: impl Into<String>) -> Error {
    with(kind, "java.lang.NegativeArraySizeException", length)
}
pub(crate) fn null_pointer(kind: ErrorKind, message: impl Into<String>) -> Error {
    with(kind, "java.lang.NullPointerException", message)
}
pub(crate) fn argument(kind: ErrorKind, message: impl Into<String>) -> Error {
    with(kind, "java.lang.IllegalArgumentException", message)
}
pub(crate) fn state(kind: ErrorKind, message: impl Into<String>) -> Error {
    with(kind, "java.lang.IllegalStateException", message)
}
pub(crate) fn number(kind: ErrorKind, message: impl Into<String>) -> Error {
    with(kind, "java.lang.NumberFormatException", message)
}
pub(crate) fn cast(kind: ErrorKind, message: impl Into<String>) -> Error {
    with(kind, "java.lang.ClassCastException", message)
}
pub(crate) fn arithmetic(kind: ErrorKind, message: impl Into<String>) -> Error {
    with(kind, "java.lang.ArithmeticException", message)
}
/// `new RuntimeException(message)`, which HTSJDK's CRAM code throws in many places.
pub(crate) fn runtime(kind: ErrorKind, message: impl Into<String>) -> Error {
    with(kind, "java.lang.RuntimeException", message)
}
