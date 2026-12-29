//! Clean-room unit 09b: the stream classes of `java.io` and `java.util.zip` as far as the products need them.
//! Written from public documents and black-box observation of the JVM, without OpenJDK source.
//! The rules named in the comments (I.., O.., Z.., L..) are in docs/stream_buffering.md.
//!
//! What these types equal is what a stream passes on to the one below it and when, what it holds back, and the
//! first exception. Dropping one of them passes nothing on: Java has no destructors.

mod buffered_input;
mod gzip_input;
mod read_line;
mod read_lines;
mod text_output;

pub use buffered_input::BufferedInput;
pub use gzip_input::{End, GzipInput, Inflate, Inflated};
pub use read_line::read_line;
pub use read_lines::{read_lines, LinesError};
pub use text_output::TextOutput;

use std::fmt;
use std::io::{self, ErrorKind, Read};

/// Default size, in bytes or chars, of `BufferedInputStream`, `BufferedOutputStream`, `BufferedReader` and
/// `BufferedWriter`, and of the byte buffers in `InputStreamReader` and `OutputStreamWriter` (rules I1, I2, I3, O1, O2, O3).
pub const BUFFER_SIZE: usize = 8192;

/// Default size of the compressed pieces that `InflaterInputStream` and `GZIPInputStream` ask for (rule Z1).
pub const INFLATER_BUFFER_SIZE: usize = 512;

/// Default size of the compressed pieces that `DeflaterOutputStream` and `GZIPOutputStream` write (rules Z5, Z7).
pub const DEFLATER_BUFFER_SIZE: usize = 512;

/// What the constructor of `GZIPOutputStream` writes (rule Z3): deflate, no flags, no time, unknown system.
pub const GZIP_HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];

/// An exception which one of the classes itself raises, as payload of an [`io::Error`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JavaError {
    /// Full name of the Java class.
    pub class: &'static str,
    /// What `getMessage()` returns.
    pub message: Option<String>,
}

impl JavaError {
    fn new(class: &'static str, message: &str) -> Self {
        JavaError { class, message: Some(message.to_string()) }
    }
}

impl fmt::Display for JavaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.message {
            Some(message) => write!(f, "{}: {}", self.class, message),
            None => f.write_str(self.class),
        }
    }
}

impl std::error::Error for JavaError {}

impl From<JavaError> for io::Error {
    fn from(error: JavaError) -> Self {
        let kind = match error.class {
            "java.io.EOFException" => ErrorKind::UnexpectedEof,
            "java.util.zip.ZipException" => ErrorKind::InvalidData,
            "java.lang.IllegalArgumentException" => ErrorKind::InvalidInput,
            _ => ErrorKind::Other,
        };
        io::Error::new(kind, error)
    }
}

/// The part of `java.io.InputStream` that [`Read`] lacks.
pub trait Available: Read {
    /// `InputStream.available()`.
    fn available(&mut self) -> io::Result<usize>;

    /// `InputStream.skip(n)`. As provided it is that of a class which does not override it: reads of at most
    /// 2048 bytes until `n` bytes or the end are reached (rule I6).
    fn skip(&mut self, n: u64) -> io::Result<u64> {
        let mut scratch = [0; 2048];
        let mut left = n;
        while left > 0 {
            let ask = left.min(2048) as usize;
            match retry(|| self.read(&mut scratch[..ask]))? {
                0 => break,
                got => left -= got as u64,
            }
        }
        Ok(n - left)
    }
}

/// `ByteArrayInputStream`: everything that is left is available.
impl Available for &[u8] {
    fn available(&mut self) -> io::Result<usize> {
        Ok(self.len())
    }
}

impl<R: Available + ?Sized> Available for &mut R {
    fn available(&mut self) -> io::Result<usize> {
        (**self).available()
    }

    fn skip(&mut self, n: u64) -> io::Result<u64> {
        (**self).skip(n)
    }
}

/// A source whose class does not override `InputStream.available()`: the answer is always 0.
#[derive(Debug)]
pub struct NoneAvailable<R>(pub R);

impl<R: Read> Read for NoneAvailable<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}

impl<R: Read> Available for NoneAvailable<R> {
    fn available(&mut self) -> io::Result<usize> {
        Ok(0)
    }
}

/// Repeats a call on the stream below while it is interrupted by a signal, which Java never shows.
fn retry<T>(mut call: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match call() {
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Remembers the length of each request.
    struct Requests<'a>(&'a [u8], Vec<usize>);

    impl Read for Requests<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.1.push(out.len());
            self.0.read(out)
        }
    }

    #[test]
    fn provided_skip() {
        let mut source = NoneAvailable(Requests(&[0; 9001], Vec::new()));
        assert_eq!(source.skip(10000).unwrap(), 9001);
        assert_eq!(source.0 .1, [2048, 2048, 2048, 2048, 1808, 999]);
        assert_eq!((source.skip(0).unwrap(), source.available().unwrap()), (0, 0));
    }

    #[test]
    fn java_errors() {
        let error = JavaError { class: "java.io.EOFException", message: None };
        assert_eq!(error.to_string(), "java.io.EOFException");
        assert_eq!(io::Error::from(error).kind(), ErrorKind::UnexpectedEof);
        let error = io::Error::from(JavaError::new("java.util.zip.ZipException", "invalid block type"));
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "java.util.zip.ZipException: invalid block type");
        assert!(error.get_ref().unwrap().is::<JavaError>());
    }
}
