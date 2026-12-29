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

//! Input adapters and complete reads for CRAM's stream-based primitives.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::{cram::thrown, seekablestream::SeekableStream, util::heap_limit};
use std::io::{self, ErrorKind, Read};

/// Java distinguishes single-byte reads from one-byte bulk reads, including
/// their effects on CountingInputStream at EOF. Both return -1 at EOF.
pub trait CramInput {
    fn read_byte(&mut self) -> io::Result<i32> {
        let mut data = [0];
        Ok(if self.read_bytes(&mut data)? == 1 {
            i32::from(data[0])
        } else {
            -1
        })
    }
    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32>;
    /// Preserve the original range for streams that clamp it to remaining data
    /// or check for EOF before validating the destination.
    fn read_range(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.read_bytes(range(data, offset, length)?)
    }
    fn skip_bytes(&mut self, length: i64) -> io::Result<i64> {
        let mut bytes = [0u8; 2048];
        let mut n = 0;
        while n < length {
            let size = (length - n).min(2048) as usize;
            let count = self.read_bytes(&mut bytes[..size])?;
            if count <= 0 {
                break;
            }
            n += i64::from(count);
        }
        Ok(n)
    }
    fn available_bytes(&self) -> io::Result<i32> {
        Ok(0)
    }
    fn mark_supported(&self) -> bool {
        false
    }
    fn mark_input(&mut self, _limit: i32) -> io::Result<()> {
        Ok(())
    }
    fn reset_input(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            ErrorKind::Unsupported,
            "mark/reset not supported",
        ))
    }
    fn close_input(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<S: CramInput + ?Sized> CramInput for &mut S {
    fn read_byte(&mut self) -> io::Result<i32> {
        (**self).read_byte()
    }
    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32> {
        (**self).read_bytes(data)
    }
    fn read_range(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        (**self).read_range(data, offset, length)
    }
    fn skip_bytes(&mut self, length: i64) -> io::Result<i64> {
        (**self).skip_bytes(length)
    }
    fn available_bytes(&self) -> io::Result<i32> {
        (**self).available_bytes()
    }
    fn mark_supported(&self) -> bool {
        (**self).mark_supported()
    }
    fn mark_input(&mut self, limit: i32) -> io::Result<()> {
        (**self).mark_input(limit)
    }
    fn reset_input(&mut self) -> io::Result<()> {
        (**self).reset_input()
    }
    fn close_input(&mut self) -> io::Result<()> {
        (**self).close_input()
    }
}

/// A borrowed slice is a forward-only input. For mark/reset use CRAMByteReader.
impl CramInput for &[u8] {
    fn read_byte(&mut self) -> io::Result<i32> {
        if let Some((&byte, tail)) = self.split_first() {
            *self = tail;
            Ok(i32::from(byte))
        } else {
            Ok(-1)
        }
    }
    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32> {
        if self.is_empty() {
            return Ok(-1);
        }
        let n = self.len().min(data.len()).min(i32::MAX as usize);
        data[..n].copy_from_slice(&self[..n]);
        *self = &self[n..];
        Ok(n as i32)
    }
    fn available_bytes(&self) -> io::Result<i32> {
        Ok(self.len().min(i32::MAX as usize) as i32)
    }
    fn skip_bytes(&mut self, length: i64) -> io::Result<i64> {
        let n = length.clamp(0, self.len() as i64);
        *self = &self[n as usize..];
        Ok(n)
    }
}

struct Native<R>(Option<R>);
impl<R: Read> CramInput for Native<R> {
    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32> {
        let input = self
            .0
            .as_mut()
            .ok_or_else(|| io::Error::new(ErrorKind::BrokenPipe, "Stream closed"))?;
        let n = data.len().min(i32::MAX as usize);
        loop {
            match input.read(&mut data[..n]) {
                Ok(0) if n > 0 => return Ok(-1),
                Ok(count) => return Ok(count as i32),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
    fn close_input(&mut self) -> io::Result<()> {
        self.0 = None;
        Ok(())
    }
}

struct Seekable<S>(S);
impl<S: SeekableStream> CramInput for Seekable<S> {
    fn read_byte(&mut self) -> io::Result<i32> {
        self.0.read()
    }
    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32> {
        self.0.readBuffer(data)
    }
    fn read_range(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.0.readRange(data, offset, length)
    }
    fn skip_bytes(&mut self, length: i64) -> io::Result<i64> {
        self.0.skip(length)
    }
    fn available_bytes(&self) -> io::Result<i32> {
        self.0.available()
    }
    fn mark_supported(&self) -> bool {
        self.0.markSupported()
    }
    fn mark_input(&mut self, limit: i32) -> io::Result<()> {
        self.0.mark(limit)
    }
    fn reset_input(&mut self) -> io::Result<()> {
        self.0.reset()
    }
    fn close_input(&mut self) -> io::Result<()> {
        self.0.close()
    }
}

pub(super) fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, msg.into())
}

pub(super) fn range(data: &mut [u8], offset: i32, length: i32) -> io::Result<&mut [u8]> {
    data.get_mut(offset as usize..)
        .and_then(|s| s.get_mut(..length as usize))
        .ok_or_else(|| thrown::index(ErrorKind::InvalidInput))
}

pub(super) fn next_buffer(input: &mut &[u8]) -> io::Result<i32> {
    let (&byte, tail) = input
        .split_first()
        .ok_or_else(|| thrown::underflow(ErrorKind::UnexpectedEof))?;
    *input = tail;
    Ok(i32::from(byte))
}

#[derive(Default, Debug)]
pub struct InputStreamUtils;

impl InputStreamUtils {
    pub const fn new() -> Self {
        Self
    }

    /// A plain Rust Read has no mark or availability guarantees.
    pub fn fromReader<R: Read>(reader: R) -> impl CramInput {
        Native(Some(reader))
    }

    /// Preserve skip, mark, reset and available from a seekable input.
    pub fn fromSeekable<S: SeekableStream>(stream: S) -> impl CramInput {
        Seekable(stream)
    }

    /// Java readFully(InputStream), until exhaustion.
    pub fn readFully(input: &mut (impl CramInput + ?Sized)) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        // IOUtil.copyStream requests Defaults.NON_ZERO_BUFFER_SIZE bytes.
        let mut chunk = vec![0; 128 * 1024];
        loop {
            let n = input.read_bytes(&mut chunk)?;
            if n <= 0 {
                return Ok(bytes);
            }
            bytes.extend_from_slice(&chunk[..n as usize]);
        }
    }

    /// Java readFully(InputStream, int).
    pub fn readFullyLength(
        input: &mut (impl CramInput + ?Sized),
        length: i32,
    ) -> io::Result<Vec<u8>> {
        if length < 0 {
            return Err(thrown::negative_size(
                ErrorKind::InvalidInput,
                length.to_string(),
            ));
        }
        heap_limit::check(length as usize)?;
        let mut bytes = vec![0; length as usize];
        Self::readFullyRange(input, &mut bytes, 0, length)?;
        Ok(bytes)
    }

    /// Java readFully(InputStream, byte[], int, int). A short read leaves
    /// all bytes already received in the destination.
    pub fn readFullyRange(
        input: &mut (impl CramInput + ?Sized),
        bytes: &mut [u8],
        offset: i32,
        length: i32,
    ) -> io::Result<()> {
        if length < 0 {
            return Err(thrown::index(ErrorKind::InvalidInput));
        }
        let mut received = 0;
        while received < length {
            let n = input.read_range(bytes, offset.wrapping_add(received), length - received)?;
            if n < 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            if n > length - received {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "read exceeded requested length",
                ));
            }
            received += n;
        }
        Ok(())
    }

    pub fn skipFully(input: &mut (impl CramInput + ?Sized), length: i64) -> io::Result<()> {
        let mut skipped = 0;
        while skipped < length {
            let n = input.skip_bytes(length - skipped)?;
            if n > 0 {
                skipped += n;
            } else if input.read_byte()? < 0 {
                return Err(io::Error::new(
                    ErrorKind::UnexpectedEof,
                    format!("Premature EOF from inputStream after skipping {skipped} byte(s)."),
                ));
            } else {
                skipped += 1;
            }
        }
        Ok(())
    }
}
