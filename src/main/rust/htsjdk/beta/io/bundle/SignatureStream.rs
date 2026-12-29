//! A replayable, owned prefix for probing file signatures.
//! The declared probe length and the actual buffer length are independent.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::util::{zip::ZlibInflate, IOUtil};
use java_behavior::stream_buffering::{GzipInput, INFLATER_BUFFER_SIZE};
use std::io::{self, BufRead, Cursor, Read, Seek, SeekFrom, Write};

#[derive(Clone, Debug)]
pub struct SignatureStream {
    prefix_length: i32,
    data: Cursor<Vec<u8>>,
    mark: u64,
}
impl SignatureStream {
    pub fn new(signaturePrefixLength: i32, signaturePrefix: impl Into<Vec<u8>>) -> Self {
        Self {
            prefix_length: signaturePrefixLength,
            data: Cursor::new(signaturePrefix.into()),
            mark: 0,
        }
    }
    pub const fn getSignaturePrefixLength(&self) -> i32 {
        self.prefix_length
    }
    pub fn available(&self) -> usize {
        self.data
            .get_ref()
            .len()
            .saturating_sub(usize::try_from(self.data.position()).unwrap_or(usize::MAX))
    }
    pub fn markSupported(&self) -> bool {
        true
    }
    pub fn mark(&mut self, _limit: i32) {
        self.mark = self.data.position()
    }
    pub fn reset(&mut self) {
        self.data.set_position(self.mark)
    }
    /// Read an unsigned byte or -1 at end of stream.
    pub fn readByte(&mut self) -> i32 {
        let pos = self.data.position();
        if self.available() == 0 {
            return -1;
        }
        self.data.set_position(pos + 1);
        i32::from(self.data.get_ref()[pos as usize])
    }
    /// Java's zero-length read also returns -1 at EOF for ByteArrayInputStream.
    pub fn readInto(&mut self, bytes: &mut [u8], offset: usize, len: usize) -> io::Result<i32> {
        let dest = bytes
            .get_mut(offset..offset.saturating_add(len))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "IndexOutOfBoundsException")
            })?;
        if self.available() == 0 {
            return Ok(-1);
        }
        Ok(self.data.read(dest)? as i32)
    }
    pub fn skip(&mut self, n: i64) -> u64 {
        let count = (n.max(0) as u64).min(self.available() as u64);
        self.data.set_position(self.data.position() + count);
        count
    }
    pub fn readAllBytes(&mut self) -> Vec<u8> {
        let n = self.available();
        let start = self.data.get_ref().len() - n;
        let v = self.data.get_ref()[start..].to_vec();
        self.data.set_position((start + n) as u64);
        v
    }
    pub fn transferTo(&mut self, out: &mut impl Write) -> io::Result<u64> {
        let n = self.available();
        let start = self.data.get_ref().len() - n;
        out.write_all(&self.data.get_ref()[start..])?;
        self.data.set_position((start + n) as u64);
        Ok(n as u64)
    }
    /// One read of `IOUtil.isGZIPInputStream(this) ? new GZIPInputStream(this) : this`. The compressed
    /// bytes that the inflater holds back are missing in this stream afterwards.
    pub(crate) fn read_decompressed(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.mark(IOUtil::GZIP_HEADER_READ_LENGTH);
        let probe = self.gzip().and_then(|mut gzip| gzip.read(&mut [0]));
        self.reset();
        match probe {
            Ok(_) => self.gzip()?.read(bytes),
            Err(_) => self.read(bytes),
        }
    }
    fn gzip(&mut self) -> io::Result<GzipInput<&mut Self, ZlibInflate>> {
        GzipInput::new(self, INFLATER_BUFFER_SIZE, ZlibInflate::new())
    }
    /// Closing a byte-array stream leaves the cursor usable.
    pub fn close(&mut self) {}
}
impl Read for SignatureStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.data.read(out)
    }
}
impl BufRead for SignatureStream {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.data.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        self.data.consume(n)
    }
}
impl Seek for SignatureStream {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.data.seek(from)
    }
}
