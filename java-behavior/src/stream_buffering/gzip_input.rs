//! Clean-room unit 09b: `java.util.zip.GZIPInputStream`.
//! Written from public documents and black-box observation of the JVM, without OpenJDK source.
//! Rules: docs/stream_buffering.md; the format is that of RFC 1952.

use super::{retry, Available, JavaError, GZIP_HEADER};
use std::io::{self, Read};

/// What one call of [`Inflate::inflate`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inflated {
    /// Bytes taken from the input.
    pub consumed: usize,
    /// Bytes written to the output.
    pub produced: usize,
    /// The end of the compressed data was recognised.
    pub finished: bool,
}

/// `java.util.zip.Inflater` for data without a zlib header (`nowrap`), and `java.util.zip.CRC32`.
pub trait Inflate {
    /// Prepares for a new stream of compressed data; the checksum is not concerned.
    fn reset(&mut self);

    /// Decodes until the input is used up, the output is full or the data end, like `inflate` of zlib. It must
    /// consume or produce something if neither slice is empty. `Err` is the message of the `DataFormatException`.
    fn inflate(&mut self, input: &[u8], output: &mut [u8]) -> Result<Inflated, String>;

    /// Adds bytes to the running CRC-32.
    fn update_crc(&mut self, bytes: &[u8]);

    /// The CRC-32 of the bytes added since the last call; starts a new one.
    fn take_crc(&mut self) -> u32;
}

/// Why the data are over. Java treats all cases alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The source ended behind a member.
    Complete,
    /// The source ended inside what could have been the header of a further member.
    CutHeader,
    /// Behind the last member are bytes which are no header.
    OtherData,
    /// The source failed where a further header could begin or continue; Java hides that exception.
    SourceFailed,
}

/// `java.util.zip.GZIPInputStream`.
#[derive(Debug)]
pub struct GzipInput<R, I> {
    source: R,
    inflater: I,
    /// `buffer[next..end]` are the bytes behind those which the inflater has used.
    buffer: Vec<u8>,
    next: usize,
    end: usize,
    state: State,
    /// Length of the present member's data, modulo 2^32.
    length: u32,
    /// The end of some member's data was seen: `available()` is 0 from then on.
    seen_end: bool,
}

#[derive(Clone, Copy, Debug)]
enum State {
    Data,
    /// The data of a member are delivered and have this checksum; its trailer is still to be read.
    Trailer(u32),
    Over(End),
}

impl<R: Read, I: Inflate> GzipInput<R, I> {
    /// `new GZIPInputStream(source, size)`: reads the header of the first member.
    pub fn new(source: R, size: usize, inflater: I) -> io::Result<Self> {
        Self::open(source, size, inflater).map_err(|(error, _)| error)
    }

    /// As [`GzipInput::new`], but a failure gives the source back.
    pub fn open(source: R, size: usize, inflater: I) -> Result<Self, (io::Error, R)> {
        if size == 0 {
            let error = JavaError::new("java.lang.IllegalArgumentException", "buffer size <= 0");
            return Err((error.into(), source));
        }
        let mut input = GzipInput {
            source,
            inflater,
            buffer: vec![0; size],
            next: 0,
            end: 0,
            state: State::Data,
            length: 0,
            seen_end: false,
        };
        match input.member_header() {
            Ok(()) => Ok(input),
            Err((error, _)) => Err((error, input.source)),
        }
    }

    /// Why the data are over; `None` as long as that is not known.
    pub fn end(&self) -> Option<End> {
        match self.state {
            State::Over(end) => Some(end),
            _ => None,
        }
    }

    /// The source.
    pub fn get_ref(&self) -> &R {
        &self.source
    }

    /// The source; what is read from it here is missing in this stream.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.source
    }

    /// The source, without the compressed bytes held back.
    pub fn into_inner(self) -> R {
        self.source
    }

    /// Reads the header of a member and prepares for its data.
    fn member_header(&mut self) -> Result<(), (io::Error, End)> {
        let bytes = Unused { held: &self.buffer[self.next..self.end], source: &mut self.source };
        let mut header = Header { bytes, crc: &mut self.inflater, cut: End::Complete };
        header.read()?;
        self.next = self.end - header.bytes.held.len();
        self.inflater.reset();
        self.inflater.take_crc();
        self.length = 0;
        self.state = State::Data;
        Ok(())
    }

    /// Reads and checks the trailer. Rule Z9: the length is not read if the checksum is wrong, and after a failure
    /// the held bytes are still there.
    fn trailer(&mut self, crc: u32) -> io::Result<()> {
        let mut bytes = Unused { held: &self.buffer[self.next..self.end], source: &mut self.source };
        for expected in [crc, self.length] {
            let mut value = [0; 4];
            for byte in value.chunks_mut(1) {
                if bytes.read(byte)? == 0 {
                    return Err(end_of_file());
                }
            }
            if u32::from_le_bytes(value) != expected {
                return Err(zip_error("Corrupt GZIP trailer"));
            }
        }
        self.next = self.end - bytes.held.len();
        Ok(())
    }

    /// Fetches the next piece of compressed data.
    fn fill(&mut self) -> io::Result<()> {
        let got = retry(|| self.source.read(&mut self.buffer))?;
        if got == 0 {
            return Err(JavaError::new("java.io.EOFException", "Unexpected end of ZLIB input stream").into());
        }
        self.next = 0;
        self.end = got;
        Ok(())
    }
}

impl<R: Read, I: Inflate> Read for GzipInput<R, I> {
    /// `read(out, 0, out.length)`, rules Z1 and Z2: returns when `out` is full or when a piece of compressed data is
    /// used up and gave something.
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            match self.state {
                State::Over(_) => return Ok(0),
                State::Trailer(crc) => {
                    self.trailer(crc)?;
                    // Rule Z2: whatever goes wrong with a further header ends the data.
                    if let Err((_, end)) = self.member_header() {
                        self.state = State::Over(end);
                    }
                }
                State::Data => {
                    let step =
                        self.inflater.inflate(&self.buffer[self.next..self.end], out).map_err(|m| zip_error(&m))?;
                    self.next += step.consumed;
                    self.length = self.length.wrapping_add(step.produced as u32);
                    self.inflater.update_crc(&out[..step.produced]);
                    if step.finished {
                        self.state = State::Trailer(self.inflater.take_crc());
                        self.seen_end = true;
                    }
                    if step.produced > 0 {
                        return Ok(step.produced);
                    }
                    if !step.finished && self.next == self.end {
                        self.fill()?;
                    }
                }
            }
        }
    }
}

impl<R: Read, I: Inflate> Available for GzipInput<R, I> {
    /// `available()`, rule Z1: 1 until the end of the first member's data was seen, then 0 for ever. The provided `skip`
    /// is right for this class (rule Z8).
    fn available(&mut self) -> io::Result<usize> {
        Ok(usize::from(!self.seen_end))
    }
}

/// The bytes behind the used ones: first those held in the buffer, then those of the source.
struct Unused<'a, R> {
    held: &'a [u8],
    source: &'a mut R,
}

impl<R: Read> Unused<'_, R> {
    /// Held bytes or, if there are none, what one call of the source gives; 0 at the end.
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.held.is_empty() {
            retry(|| self.source.read(out))
        } else {
            self.held.read(out)
        }
    }
}

/// Reads one header (RFC 1952, section 2.3), rules Z1, Z2, Z6 and Z10.
struct Header<'a, R, I> {
    bytes: Unused<'a, R>,
    crc: &'a mut I,
    /// What it means for the data before this header if the source ends now.
    cut: End,
}

impl<R: Read, I: Inflate> Header<'_, R, I> {
    /// With an error comes what it means if this was not the first header.
    fn read(&mut self) -> Result<(), (io::Error, End)> {
        const FHCRC: u8 = 2;
        const FEXTRA: u8 = 4;
        const FNAME: u8 = 8;
        const FCOMMENT: u8 = 16;

        let other = |message| Err((zip_error(message), End::OtherData));
        let first = self.byte()?;
        self.cut = if first == GZIP_HEADER[0] { End::CutHeader } else { End::OtherData };
        if [first, self.byte()?] != GZIP_HEADER[..2] {
            return other("Not in GZIP format");
        }
        if self.byte()? != GZIP_HEADER[2] {
            return other("Unsupported compression method");
        }
        let flags = self.byte()?;
        self.skip(6)?;
        if flags & FEXTRA != 0 {
            let length = u16::from_le_bytes([self.byte()?, self.byte()?]);
            self.skip(length.into())?;
        }
        if flags & FNAME != 0 {
            while self.byte()? != 0 {}
        }
        if flags & FCOMMENT != 0 {
            while self.byte()? != 0 {}
        }
        if flags & FHCRC != 0 {
            let expected = self.crc.take_crc() as u16;
            if u16::from_le_bytes([self.byte()?, self.byte()?]) != expected {
                return other("Corrupt GZIP header");
            }
        }
        Ok(())
    }

    fn byte(&mut self) -> Result<u8, (io::Error, End)> {
        let mut byte = [0];
        self.some(&mut byte)?;
        Ok(byte[0])
    }

    /// Rule Z6: asks for at most 128 bytes at a time.
    fn skip(&mut self, mut n: usize) -> Result<(), (io::Error, End)> {
        let mut scratch = [0; 128];
        while n > 0 {
            n -= self.some(&mut scratch[..n.min(128)])?;
        }
        Ok(())
    }

    /// At least one byte, and at most as many as fit.
    fn some(&mut self, out: &mut [u8]) -> Result<usize, (io::Error, End)> {
        match self.bytes.read(out) {
            Ok(0) => Err((end_of_file(), self.cut)),
            Ok(n) => {
                self.crc.update_crc(&out[..n]);
                Ok(n)
            }
            Err(error) => Err((error, End::SourceFailed)),
        }
    }
}

/// `ZipException`
fn zip_error(message: &str) -> io::Error {
    JavaError::new("java.util.zip.ZipException", message).into()
}

/// `EOFException` without a message
fn end_of_file() -> io::Error {
    JavaError { class: "java.io.EOFException", message: None }.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decodes a single stored block (RFC 1951, section 3.2.4) that lies in the input as a whole.
    #[derive(Default)]
    struct Stored {
        left: Option<usize>,
        crc: u32,
    }

    impl Inflate for Stored {
        fn reset(&mut self) {
            self.left = None;
        }
        fn inflate(&mut self, input: &[u8], output: &mut [u8]) -> Result<Inflated, String> {
            let (mut consumed, mut left) = (0, self.left.unwrap_or(0));
            if self.left.is_none() {
                match input {
                    [] => return Ok(Inflated { consumed: 0, produced: 0, finished: false }),
                    [1, low, high, _, _, ..] => (consumed, left) = (5, u16::from_le_bytes([*low, *high]) as usize),
                    _ => return Err("invalid block type".to_string()),
                }
            }
            let produced = left.min(output.len()).min(input.len() - consumed);
            output[..produced].copy_from_slice(&input[consumed..consumed + produced]);
            self.left = Some(left - produced);
            Ok(Inflated { consumed: consumed + produced, produced, finished: left == produced })
        }
        fn update_crc(&mut self, bytes: &[u8]) {
            self.crc = !bytes.iter().fold(!self.crc, |crc, byte| {
                (0..8).fold(crc ^ u32::from(*byte), |c, _| (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg()))
            });
        }
        fn take_crc(&mut self) -> u32 {
            std::mem::take(&mut self.crc)
        }
    }

    /// A member with the data "123456789", whose CRC-32 is cbf43926.
    fn member() -> Vec<u8> {
        [&GZIP_HEADER[..], &[1, 9, 0, 246, 255], b"123456789", &[0x26, 0x39, 0xf4, 0xcb, 9, 0, 0, 0]].concat()
    }

    fn read(file: &[u8]) -> (Vec<u8>, Option<End>, Option<String>) {
        let mut data = Vec::new();
        let mut input = GzipInput::new(file, 512, Stored::default()).unwrap();
        let error = input.read_to_end(&mut data).err();
        (data, input.end(), error.map(|e| e.to_string()))
    }

    #[test]
    fn members_and_what_follows_them() {
        let one = member();
        let twice = b"123456789123456789".to_vec();
        for (tail, end) in [
            (&b""[..], End::Complete),
            (b"\x1f", End::CutHeader),
            (b"\x1f\x8b\x08\0\0", End::CutHeader),
            (b"\0", End::OtherData),
            (b"\x1f\x8b\x07", End::OtherData),
        ] {
            assert_eq!(read(&[&one, &one, tail].concat()), (twice.clone(), Some(end), None));
        }
    }

    #[test]
    fn damage() {
        let mut file = member();
        let cut = "java.io.EOFException".to_string();
        assert_eq!(read(&file[..30]), (b"123456789".to_vec(), None, Some(cut)));
        file[24] ^= 1;
        let corrupt = "java.util.zip.ZipException: Corrupt GZIP trailer".to_string();
        assert_eq!(read(&file), (b"123456789".to_vec(), None, Some(corrupt)));
    }

    #[test]
    fn failed_open_returns_the_source() {
        let (error, rest) = GzipInput::open(&b"PK\x03\x04"[..], 512, Stored::default()).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            (error.to_string().as_str(), rest),
            ("java.util.zip.ZipException: Not in GZIP format", &b"\x03\x04"[..])
        );
        let (error, _) = GzipInput::open(&b""[..], 0, Stored::default()).err().unwrap();
        assert_eq!(error.to_string(), "java.lang.IllegalArgumentException: buffer size <= 0");
    }

    #[test]
    fn optional_header_fields() {
        // FTEXT, FHCRC, FEXTRA, FNAME, FCOMMENT; the checksum of the header is its CRC-32 modulo 2^16.
        let mut header = b"\x1f\x8b\x08\x1f\0\0\0\0\0\xff\x02\0xxname\0comment\0".to_vec();
        let mut crc = Stored::default();
        crc.update_crc(&header);
        header.extend((crc.take_crc() as u16).to_le_bytes());
        let mut file = [&header[..], &member()[10..]].concat();
        assert_eq!(read(&file).0, b"123456789");
        file[header.len() - 1] ^= 1;
        let error = GzipInput::new(&file[..], 512, Stored::default()).err().unwrap();
        assert_eq!(error.to_string(), "java.util.zip.ZipException: Corrupt GZIP header");
    }
}
