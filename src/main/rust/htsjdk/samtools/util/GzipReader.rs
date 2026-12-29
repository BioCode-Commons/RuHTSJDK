//! Gzip input as `java.util.zip.GZIPInputStream` reads it.
//!
//! Java reads one member after the other. If the bytes behind a member are no
//! complete gzip header, the data end there without an error. A file that was
//! cut or damaged at such a place loses all that follows. HTSJDK keeps silent
//! about this. Here the result is the same, but a warning names the file.

use super::{input_warnings, zip::ZlibInflate, CharacterReads, RuntimeIOException};
use java_behavior::stream_buffering::{Available, End, GzipInput, JavaError, INFLATER_BUFFER_SIZE};
use std::{
    io::{self, BufReader, Read},
    path::Path,
};

/// The input with the class and the message of Java's exceptions.
fn open<R: Read>(input: R) -> io::Result<GzipInput<R, ZlibInflate>> {
    GzipInput::new(input, INFLATER_BUFFER_SIZE, ZlibInflate::new()).map_err(as_checked)
}
fn as_checked(e: io::Error) -> io::Error {
    match e.get_ref().and_then(|e| e.downcast_ref::<JavaError>()) {
        Some(java) => RuntimeIOException::checked_of(e.kind(), java.class, java.message.clone()),
        None => e,
    }
}

/// `IOUtil.isGZIPInputStream`: a header and the first byte can be read.
pub(crate) fn is_gzip(input: impl Read) -> bool {
    open(input).is_ok_and(|mut input| input.read(&mut [0]).is_ok())
}

/// The length of the header at the start of `bytes`. `UnexpectedEof` if it goes on behind them.
pub(crate) fn gzip_header_length(bytes: &[u8]) -> io::Result<usize> {
    let mut rest = bytes;
    open(&mut rest)?;
    Ok(bytes.len() - rest.len())
}

pub(crate) struct GzipReader<R> {
    input: GzipInput<R, ZlibInflate>,
    /// For the warning, until it is given.
    name: Option<String>,
}

impl<R: Read> GzipReader<R> {
    /// The input is read as it is, a header byte by byte. Like Java's constructor
    /// this fails if there is no header. The path is only for the warning.
    pub(crate) fn new(input: R, path: Option<&Path>) -> io::Result<Self> {
        Ok(Self {
            input: open(input)?,
            name: Some(path.map_or_else(|| "A gzip stream".into(), |p| p.display().to_string())),
        })
    }
    /// The bytes behind an InputStreamReader and a BufferedReader of this size.
    pub(crate) fn text(self, size: usize) -> CharacterReads<Self> {
        CharacterReads::new(self, size).joined()
    }
    /// The bytes for a consumer that always asks for this size, and only when it
    /// has nothing left.
    pub(crate) fn joined(self, size: usize) -> JoinedReads<R> {
        JoinedReads {
            input: self,
            size,
            buffer: vec![0; size + size.max(64 * 1024)],
            given: 0,
            filled: 0,
            failure: None,
        }
    }
    fn warn_about_end(&mut self) {
        let problem = match self.input.end() {
            None | Some(End::Complete) => return,
            Some(End::CutHeader) => {
                "ends inside the header of a compressed block. It is probably truncated."
            }
            Some(End::OtherData) => {
                "has other data behind a compressed block. Nothing from there on was read."
            }
            Some(End::SourceFailed) => {
                "could not be read behind a compressed block. Nothing from there on was used."
            }
        };
        if let Some(name) = self.name.take() {
            input_warnings::warn(&name, problem);
        }
    }
}
impl<R: Read> GzipReader<Whole<R>> {
    /// For a file, or another input without a buffer.
    pub(crate) fn from_read(input: R, path: Option<&Path>) -> io::Result<Self> {
        Self::new(Whole::new(input), path)
    }
}

impl<R: Read> Read for GzipReader<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = self.input.read(bytes).map_err(as_checked)?;
        if count == 0 {
            self.warn_about_end();
        }
        Ok(count)
    }
}
impl<R: Read> Available for GzipReader<R> {
    fn available(&mut self) -> io::Result<usize> {
        self.input.available()
    }
}

/// Makes several reads of the consumer at once. Each has the size of the
/// consumer's request, because a read that fails loses what it has decoded, and
/// that depends on its size. A failure waits until all before it was read.
pub(crate) struct JoinedReads<R> {
    input: GzipReader<R>,
    size: usize,
    /// The bytes `given..filled` are still to be read.
    buffer: Vec<u8>,
    given: usize,
    filled: usize,
    failure: Option<io::Error>,
}
impl<R: Read> JoinedReads<R> {
    // Equivalence: EQH-GZIP-PIECES
    fn fill(&mut self) -> io::Result<()> {
        (self.given, self.filled) = (0, 0);
        if let Some(e) = self.failure.take() {
            return Err(e);
        }
        while let Some(room) = self.buffer.get_mut(self.filled..self.filled + self.size) {
            match self.input.read(room) {
                Ok(0) => break,
                Ok(count) => self.filled += count,
                Err(e) if self.filled == 0 => return Err(e),
                Err(e) => {
                    self.failure = Some(e);
                    break;
                }
            }
        }
        Ok(())
    }
}
impl<R: Read> Read for JoinedReads<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.given == self.filled {
            self.fill()?;
        }
        let count = (&self.buffer[self.given..self.filled]).read(bytes)?;
        self.given += count;
        Ok(count)
    }
}

/// A buffer that gives as many bytes as were asked for, as a file does. The
/// compressed data have to be cut into the same pieces as in Java, because a
/// piece that fails loses what it has already given.
pub(crate) struct Whole<R> {
    input: BufReader<R>,
    /// Came behind some bytes of the last read. A source can go on after a failure.
    failure: Option<io::Error>,
}
impl<R: Read> Whole<R> {
    pub(crate) fn new(input: R) -> Self {
        Self {
            input: BufReader::with_capacity(32 * 1024, input),
            failure: None,
        }
    }
}
impl<R: Read> Read for Whole<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if let Some(e) = self.failure.take() {
            return Err(e);
        }
        let mut filled = 0;
        while filled < bytes.len() {
            match self.input.read(&mut bytes[filled..]) {
                Ok(0) => break,
                Ok(count) => filled += count,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if filled == 0 => return Err(e),
                Err(e) => {
                    self.failure = Some(e);
                    break;
                }
            }
        }
        Ok(filled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write;

    fn member(size: usize) -> Vec<u8> {
        let mut random = 1u32;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        for _ in 0..size {
            random = random.wrapping_mul(69_069).wrapping_add(1);
            encoder.write_all(&[(random >> 24) as u8 & 63]).unwrap();
        }
        encoder.finish().unwrap()
    }
    /// The sizes of the reads through a buffer of 10,000 units, then the failure.
    fn reads(bytes: &[u8]) -> (Vec<usize>, String) {
        let mut reader = GzipReader::from_read(bytes, None).unwrap().text(10_000);
        let mut sizes = Vec::new();
        loop {
            match reader.read(&mut [0; 10_000]) {
                Ok(0) => return (sizes, String::new()),
                Ok(n) => sizes.push(n),
                Err(e) => return (sizes, e.to_string()),
            }
        }
    }

    /// Joined reads and single ones of the same size give the same bytes before
    /// the same failure.
    #[test]
    fn joined_reads_lose_as_much_as_single_ones() {
        fn drain(mut input: impl Read, size: usize) -> (Vec<u8>, String) {
            let (mut bytes, mut buffer) = (Vec::new(), vec![0; size]);
            loop {
                match input.read(&mut buffer) {
                    Ok(0) => return (bytes, String::new()),
                    Ok(count) => bytes.extend_from_slice(&buffer[..count]),
                    Err(e) => return (bytes, e.to_string()),
                }
            }
        }
        let data = [member(9_000), member(70_000), member(300)].concat();
        for at in (20..data.len()).step_by(211) {
            let mut damaged = data.clone();
            damaged[at] ^= 0x55;
            for input in [&damaged[..], &data[..at]] {
                for size in [10, 1_000, 512_000] {
                    let open = || GzipReader::from_read(input, None).unwrap();
                    assert_eq!(drain(open().joined(size), size), drain(open(), size));
                }
            }
        }
    }

    /// The failure comes behind some bytes, and the source goes on after it.
    #[test]
    fn a_failure_of_the_source_is_not_lost() {
        struct FailsOnce<'a>(&'a [u8], Option<&'a [u8]>);
        impl Read for FailsOnce<'_> {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                match (self.0.read(bytes)?, self.1) {
                    (0, Some(rest)) => {
                        (self.0, self.1) = (rest, None);
                        Err(io::Error::other("once"))
                    }
                    (count, _) => Ok(count),
                }
            }
        }
        let data = member(9_000);
        for at in (10..data.len()).step_by(37) {
            let (start, rest) = data.split_at(at);
            let open = || GzipReader::from_read(FailsOnce(start, Some(rest)), None).unwrap();
            let readers: [Box<dyn Read>; 3] = [
                Box::new(open()),
                Box::new(open().joined(1_000)),
                Box::new(open().text(10_000)),
            ];
            for mut reader in readers {
                let error = io::copy(&mut reader, &mut io::sink()).unwrap_err();
                assert_eq!(error.to_string(), "once", "at {at}");
            }
        }
    }

    #[test]
    fn text_is_read_as_by_java() {
        let data = member(25_000);
        let full = vec![10_000, 10_000, 5_000];
        assert_eq!(reads(&data), (full.clone(), String::new()));
        let mut flags = data.clone();
        flags[3] |= 0xe0;
        assert!(is_gzip(&flags[..]) && !is_gzip(&flags[..9]));
        assert_eq!(reads(&flags), (full.clone(), String::new()));
        let cut = "Unexpected end of ZLIB input stream";
        let short = &data[..data.len() - 20];
        assert_eq!(reads(short), (full[..2].into(), cut.into()));
        // Behind the first member nothing is available. Less is lost there.
        for second in [&data, &flags] {
            let twice = [&data[..], second].concat();
            let (sizes, failure) = reads(&twice);
            assert_eq!((sizes, failure.as_str()), (vec![10_000; 5], ""));
            let (sizes, failure) = reads(&twice[..twice.len() - 20]);
            assert!(sizes.iter().sum::<usize>() > 49_900);
            assert_eq!(failure, cut);
        }
        // The end of the checksum is missing, or it is wrong.
        let class = "java.io.EOFException";
        let short = &data[..data.len() - 3];
        assert_eq!(reads(short), (full.clone(), class.into()));
        let mut wrong = data.clone();
        *wrong.last_mut().unwrap() ^= 1;
        let trailer = "Corrupt GZIP trailer";
        assert_eq!(reads(&wrong), (full, trailer.into()));
    }
}
