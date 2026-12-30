/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! A CRAM block preserves the original compressed payload. Decoding is a
//! separate operation and requires a codec available in the compressor cache.
#![allow(non_snake_case)]
use super::{BlockCompressionMethod as Method, BlockContentType as Content};
use crate::htsjdk::samtools::{
    cram::{
        common::{CRAMVersion, CramVersions},
        compression::{ExternalCompressor, GZIPExternalCompressor},
        io::{CRC32InputStream, CRC32OutputStream, CramInput, CramInt, InputStreamUtils, ITF8},
        structure::CompressorCache,
        CRAMException,
    },
    util::RuntimeEOFException,
};
use std::{
    borrow::Cow,
    cell::Cell,
    fmt,
    io::{self, ErrorKind, Write},
};

thread_local! {
    // A launcher's Defaults.COMPRESSION_LEVEL can differ from the CRAM
    // profile used for data series. Only synchronous file headers use it.
    static FILE_HEADER_LEVEL: Cell<Option<i32>> = const { Cell::new(None) };
}

// A block checksum mismatch is a RuntimeException in Java, unlike an
// error raised by the underlying input. Retain its type through io::Error
// without classifying unrelated errors by the text of their diagnostics.
#[derive(Debug)]
struct BlockCrcMismatch(String);

impl fmt::Display for BlockCrcMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BlockCrcMismatch {}

#[derive(Clone, Debug)]
pub struct Block {
    method: Method,
    content_type: Content,
    content_id: i32,
    compressed: Vec<u8>,
    uncompressed_length: i32,
}

fn invalid_block(error: CRAMException) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}
fn size(data: &[u8]) -> io::Result<i32> {
    i32::try_from(data.len())
        .map_err(|_| io::Error::new(ErrorKind::InvalidInput, "Input exceeds Java array length"))
}

impl Block {
    pub const NO_CONTENT_ID: i32 = 0;

    /// Generic construction also covers legacy external IDs seen on disk.
    /// The public external-block factory additionally checks for negative IDs.
    pub fn new(
        method: Method,
        content_type: Content,
        content_id: i32,
        compressed: impl Into<Vec<u8>>,
        uncompressed_length: i32,
    ) -> io::Result<Self> {
        let compressed = compressed.into();
        size(&compressed)?;
        Self {
            method,
            content_type,
            content_id,
            compressed,
            uncompressed_length,
        }
        .validate()
    }
    fn validate(self) -> io::Result<Self> {
        if self.content_type != Content::EXTERNAL && self.content_id != Self::NO_CONTENT_ID {
            return Err(invalid_block(CRAMException::withMessage(
                "Cannot set a Content ID for non-external blocks.",
            )));
        }
        Ok(self)
    }
    fn createRawNonExternalBlock(
        content_type: Content,
        data: impl Into<Vec<u8>>,
    ) -> io::Result<Self> {
        if content_type == Content::EXTERNAL {
            return Err(invalid_block(CRAMException::withMessage(
                "Code error: cannot use the non-external factory method for EXTERNAL blocks.",
            )));
        }
        let data = data.into();
        let length = size(&data)?;
        Self::new(Method::RAW, content_type, Self::NO_CONTENT_ID, data, length)
    }
    /// Scope a launcher's default GZIP level to synchronous CRAM file
    /// header creation. Nested calls and unwinding restore the old value.
    pub fn with_file_header_compression_level<T>(
        level: i32,
        create: impl FnOnce() -> T,
    ) -> io::Result<T> {
        if !(0..=9).contains(&level) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Invalid CRAM header compression level",
            ));
        }
        struct Restore(Option<i32>);
        impl Drop for Restore {
            fn drop(&mut self) {
                FILE_HEADER_LEVEL.set(self.0);
            }
        }
        let _restore = Restore(FILE_HEADER_LEVEL.replace(Some(level)));
        Ok(create())
    }

    pub fn createGZIPFileHeaderBlock(data: impl AsRef<[u8]>) -> io::Result<Self> {
        let data = data.as_ref();
        let length = size(data)?;
        let codec = match FILE_HEADER_LEVEL.get() {
            Some(level) => GZIPExternalCompressor::withCompressionLevel(level)?,
            None => GZIPExternalCompressor::new(),
        };
        let compressed = codec.compress(data, None)?.into_owned();
        Self::new(
            Method::GZIP,
            Content::FILE_HEADER,
            Self::NO_CONTENT_ID,
            compressed,
            length,
        )
    }
    pub fn createRawCompressionHeaderBlock(data: impl Into<Vec<u8>>) -> io::Result<Self> {
        Self::createRawNonExternalBlock(Content::COMPRESSION_HEADER, data)
    }
    pub fn createRawSliceHeaderBlock(data: impl Into<Vec<u8>>) -> io::Result<Self> {
        Self::createRawNonExternalBlock(Content::MAPPED_SLICE, data)
    }
    pub fn createRawCoreDataBlock(data: impl Into<Vec<u8>>) -> io::Result<Self> {
        Self::createRawNonExternalBlock(Content::CORE, data)
    }
    pub fn createExternalBlock(
        method: Method,
        content_id: i32,
        compressed: impl Into<Vec<u8>>,
        uncompressed_length: i32,
    ) -> io::Result<Self> {
        if content_id < 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Invalid external block content id",
            ));
        }
        Self::new(
            method,
            Content::EXTERNAL,
            content_id,
            compressed,
            uncompressed_length,
        )
    }
    pub const fn getCompressionMethod(&self) -> Method {
        self.method
    }
    pub const fn getContentType(&self) -> Content {
        self.content_type
    }
    pub const fn getContentId(&self) -> i32 {
        self.content_id
    }
    fn require_raw(&self) -> io::Result<()> {
        if self.method != Method::RAW {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "getRawContent should only be called on blocks with RAW compression method",
            ));
        }
        Ok(())
    }
    pub fn getRawContent(&self) -> io::Result<&[u8]> {
        self.require_raw()?;
        Ok(&self.compressed)
    }
    pub fn getRawContentMut(&mut self) -> io::Result<&mut [u8]> {
        self.require_raw()?;
        Ok(&mut self.compressed)
    }
    pub fn getUncompressedContent(&self, cache: &mut CompressorCache) -> io::Result<Cow<'_, [u8]>> {
        let codec = cache
            .getCompressorForMethod(self.method, <dyn ExternalCompressor>::NO_COMPRESSION_ARG)?;
        let raw = codec.uncompress(&self.compressed)?;
        if raw.len() != self.uncompressed_length as usize {
            return Err(invalid_block(CRAMException::withMessage(format!(
                "Block uncompressed length did not match expected length: {:04x} vs {:04x}",
                self.uncompressed_length,
                raw.len()
            ))));
        }
        Ok(raw)
    }
    pub const fn getUncompressedContentSize(&self) -> i32 {
        self.uncompressed_length
    }
    pub fn getCompressedContent(&self) -> &[u8] {
        &self.compressed
    }
    pub fn getCompressedContentMut(&mut self) -> &mut [u8] {
        &mut self.compressed
    }
    pub fn getCompressedContentSize(&self) -> i32 {
        self.compressed.len() as i32
    }

    pub(in crate::htsjdk::samtools) fn is_crc_mismatch(error: &io::Error) -> bool {
        error.get_ref().is_some_and(|e| e.is::<BlockCrcMismatch>())
    }

    pub fn read(version: &CRAMVersion, input: &mut (impl CramInput + ?Sized)) -> io::Result<Self> {
        let block = if version.getMajor() >= CramVersions::CRAM_v3.getMajor() {
            let mut crc = CRC32InputStream::new(input);
            let block = Self::read_body(&mut crc)?;
            let expected = crc.getCRC32();
            // The stream overload of CramInt folds missing checksum bytes
            // into the value as -1, which the comparison must observe.
            let actual = CramInt::readInt32(&mut crc)?;
            if expected != actual {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    BlockCrcMismatch(format!(
                        "Block CRC32 mismatch, actual: {actual:04x} expected: {expected:04x}"
                    )),
                ));
            }
            block
        } else {
            Self::read_body(input)?
        };
        // The checksum is checked before the content ID constraint.
        block.validate()
    }
    fn read_body(input: &mut (impl CramInput + ?Sized)) -> io::Result<Self> {
        fn eof(e: io::Error) -> io::Error {
            if e.kind() == ErrorKind::UnexpectedEof && e.get_ref().is_none() {
                io::Error::new(ErrorKind::UnexpectedEof, RuntimeEOFException::new())
            } else {
                e
            }
        }
        let method = Method::byId(input.read_byte()?).map_err(invalid_block)?;
        let content_type = Content::byId(input.read_byte()?).map_err(invalid_block)?;
        let content_id = ITF8::readUnsignedITF8(input).map_err(eof)?;
        let compressed_length = ITF8::readUnsignedITF8(input).map_err(eof)?;
        let uncompressed_length = ITF8::readUnsignedITF8(input).map_err(eof)?;
        if compressed_length < 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                compressed_length.to_string(),
            ));
        }
        // Grow with the input so a corrupt size alone cannot force a
        // multi-gigabyte allocation. Keep the original destination offsets.
        let mut compressed = Vec::new();
        let mut received = 0;
        while received < compressed_length {
            let count = (compressed_length - received).min(1024 * 1024);
            compressed
                .try_reserve(count as usize)
                .map_err(io::Error::other)?;
            compressed.resize((received + count) as usize, 0);
            InputStreamUtils::readFullyRange(input, &mut compressed, received, count)
                .map_err(eof)?;
            received += count;
        }
        Ok(Self {
            method,
            content_type,
            content_id,
            compressed,
            uncompressed_length,
        })
    }
    pub fn write(
        &self,
        version: &CRAMVersion,
        output: &mut (impl Write + ?Sized),
    ) -> io::Result<()> {
        if version.getMajor() >= CramVersions::CRAM_v3.getMajor() {
            let mut crc = CRC32OutputStream::new(&mut *output);
            self.doWrite(&mut crc)?;
            let checksum = crc.getCrc32_LittleEndian();
            output.write_all(&checksum)
        } else {
            self.doWrite(output)
        }
    }
    fn doWrite(&self, output: &mut (impl Write + ?Sized)) -> io::Result<()> {
        output.write_all(&[self.method.getMethodId() as u8])?;
        output.write_all(&[self.content_type.getContentTypeId() as u8])?;
        ITF8::writeUnsignedITF8(self.content_id, output)?;
        ITF8::writeUnsignedITF8(self.getCompressedContentSize(), output)?;
        ITF8::writeUnsignedITF8(self.uncompressed_length, output)?;
        output.write_all(&self.compressed)
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "method={}, type={}, id={}, raw size={}, compressed size={}",
            self.method,
            self.content_type,
            self.content_id,
            self.uncompressed_length,
            self.compressed.len()
        )
    }
}
