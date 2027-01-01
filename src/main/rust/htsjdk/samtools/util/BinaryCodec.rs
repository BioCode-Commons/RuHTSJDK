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
//! HTSJDK primitive I/O in little-endian order. The explicit byte-array
//! constructor supports knownAtEof. Other streams never speculate about EOF.
//! Required reads return io::Error carrying RuntimeEOFException on exhaustion.
//! Underlying stream failures carry RuntimeIOException and preserve the cause.
//! Use fromCramInput for sources whose Java read overloads have distinct
//! effects, including counting streams and seekable inputs.
#![allow(non_snake_case)]

use super::super::{FileTruncatedException, SAMFormatException};
use super::{IOUtilOutput, RuntimeEOFException, RuntimeIOException, StringUtil};
use crate::htsjdk::samtools::cram::io::CramInput;
use crate::htsjdk::samtools::seekablestream::SeekableStream;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;

enum Output<'a> {
    Borrowed(&'a mut dyn Write),
    Stream(Box<dyn Write + 'a>),
    BufferedFile(Box<BufWriter<File>>),
    File(IOUtilOutput),
}

impl Drop for Output<'_> {
    fn drop(&mut self) {
        if let Self::File(file) = self {
            file.abort();
        }
    }
}

enum Input<'a> {
    Borrowed(&'a mut dyn Read),
    Bytes(&'a [u8]),
    Stream(Box<dyn Read + 'a>),
    BufferedFile(Box<BufReader<File>>),
    Cram(CramReader<'a>),
}

// Preserve the ordinary Read view exposed by getInputStream. BinaryCodec
// itself dispatches single-byte and range reads to the original overloads.
struct CramReader<'a>(Box<dyn CramInput + 'a>);

impl Read for CramReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        Ok(self.0.read_bytes(bytes)?.max(0) as usize)
    }
}

// Retain the caller's logical cursor while dispatching the same overloads
// as an owned InputStreamUtils::fromSeekable adapter.
struct BorrowedSeekable<'a>(&'a mut dyn SeekableStream);

impl CramInput for BorrowedSeekable<'_> {
    fn read_byte(&mut self) -> io::Result<i32> {
        self.0.read()
    }

    fn read_bytes(&mut self, bytes: &mut [u8]) -> io::Result<i32> {
        self.0.readBuffer(bytes)
    }

    fn read_range(&mut self, bytes: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.0.readRange(bytes, offset, length)
    }

    fn close_input(&mut self) -> io::Result<()> {
        self.0.close()
    }
}

#[derive(Default)]
pub struct BinaryCodec<'a> {
    input: Option<Input<'a>>,
    output: Option<Output<'a>>,
    input_name: Option<String>,
    output_name: Option<String>,
    writing: bool,
    // The ranged input callback can observe the whole destination, including
    // bytes left by an earlier operation or a failed partial read.
    primitive: [u8; 8],
    scratch: [u8; 16],
}

impl<'a> BinaryCodec<'a> {
    pub const MAX_UBYTE: i64 = u8::MAX as i64;
    pub const MAX_USHORT: i64 = u16::MAX as i64;
    pub const MAX_UINT: i64 = u32::MAX as i64;

    pub fn new() -> Self {
        Self::default()
    }

    /// The File, Path and String constructors use a basename for diagnostics.
    /// Writing creates or truncates the supplied path.
    pub fn open(path: impl AsRef<Path>, writing: bool) -> io::Result<Self> {
        const CAPACITY: usize = 128 * 1024;
        let path = path.as_ref();
        if writing {
            Ok(Self {
                output: Some(Output::BufferedFile(Box::new(Self::create_output(path)?))),
                output_name: path.file_name().map(|s| s.to_string_lossy().into_owned()),
                writing: true,
                ..Self::default()
            })
        } else {
            let file = File::open(path)
                .map_err(|e| io_failure(format!("Error opening: {}", path.display()), e))?;
            Ok(Self {
                input: Some(Input::BufferedFile(Box::new(BufReader::with_capacity(
                    CAPACITY, file,
                )))),
                input_name: path.file_name().map(|s| s.to_string_lossy().into_owned()),
                ..Self::default()
            })
        }
    }

    fn create_output(path: &Path) -> io::Result<BufWriter<File>> {
        let file = File::create(path)
            .map_err(|e| io_failure(format!("Error opening: {}", path.display()), e))?;
        Ok(BufWriter::with_capacity(128 * 1024, file))
    }

    pub(crate) fn open_output<W: Write + 'a>(
        path: &Path,
        wrap: impl FnOnce(BufWriter<File>) -> W,
    ) -> io::Result<Self> {
        let mut codec = Self::fromOutputStream(wrap(Self::create_output(path)?));
        codec.output_name = path.file_name().map(|s| s.to_string_lossy().into_owned());
        Ok(codec)
    }

    /// Plain Rust readers expose only bulk reads. Use fromCramInput to
    /// preserve Java overloads when wrapping an HTSJDK stream.
    pub fn fromInputStream(input: impl Read + 'a) -> Self {
        let mut codec = Self::new();
        codec.setInputStream(input);
        codec
    }

    /// Preserve read(), read(byte[], int, int) and close() on an HTSJDK input.
    pub fn fromCramInput(input: impl CramInput + 'a) -> Self {
        let mut codec = Self::new();
        codec.setCramInput(input);
        codec
    }

    /// Borrow a seekable stream without erasing its single-byte read behavior.
    pub fn fromSeekable(input: &'a mut dyn SeekableStream) -> Self {
        Self::fromCramInput(BorrowedSeekable(input))
    }

    pub fn fromBytes(bytes: &'a [u8]) -> Self {
        let mut codec = Self::new();
        codec.setInputBytes(bytes);
        codec
    }

    /// Keep the file's explicit close operation. Call [Self::close] on
    /// success to finish gzip and report any trailer errors. Dropping or
    /// replacing an unclosed output preserves only bytes already emitted.
    pub fn fromIOUtilOutput(output: IOUtilOutput) -> Self {
        let mut codec = Self::new();
        codec.setIOUtilOutput(output);
        codec
    }

    pub(crate) fn is_record_writer(&self) -> bool {
        matches!(self.output, Some(Output::Borrowed(_)))
    }

    pub(crate) fn borrowed_reader(input: &'a mut dyn Read) -> Self {
        Self {
            input: Some(Input::Borrowed(input)),
            ..Self::default()
        }
    }

    pub(crate) fn borrowed_writer(output: &'a mut dyn Write) -> Self {
        Self {
            writing: true,
            output: Some(Output::Borrowed(output)),
            ..Self::default()
        }
    }

    /// Generic writers are flushed on close. For gzip files opened by
    /// IOUtil, use [Self::fromIOUtilOutput] to retain close and abort semantics.
    pub fn fromOutputStream(output: impl Write + 'a) -> Self {
        let mut codec = Self::new();
        codec.setOutputStream(output);
        codec
    }

    pub fn setInputStream(&mut self, input: impl Read + 'a) {
        self.input = Some(Input::Stream(Box::new(input)));
        self.writing = false;
    }

    pub fn setCramInput(&mut self, input: impl CramInput + 'a) {
        self.input = Some(Input::Cram(CramReader(Box::new(input))));
        self.writing = false;
    }

    pub fn setSeekable(&mut self, input: &'a mut dyn SeekableStream) {
        self.setCramInput(BorrowedSeekable(input));
    }

    /// Equivalent to installing a Java ByteArrayInputStream.
    pub fn setInputBytes(&mut self, bytes: &'a [u8]) {
        self.input = Some(Input::Bytes(bytes));
        self.writing = false;
    }

    /// Install a file with the same lifecycle as [Self::fromIOUtilOutput].
    pub fn setIOUtilOutput(&mut self, output: IOUtilOutput) {
        self.output = Some(Output::File(output));
        self.writing = true;
    }

    pub fn setOutputStream(&mut self, output: impl Write + 'a) {
        self.output = Some(Output::Stream(Box::new(output)));
        self.writing = true;
    }

    pub fn getInputStream(&mut self) -> Option<&mut (dyn Read + 'a)> {
        match self.input.as_mut()? {
            Input::Bytes(data) => Some(data),
            Input::Borrowed(stream) => Some(&mut **stream),
            Input::Stream(stream) => Some(&mut **stream),
            Input::BufferedFile(reader) => Some(&mut **reader),
            Input::Cram(reader) => Some(reader),
        }
    }

    pub fn getOutputStream(&mut self) -> Option<&mut (dyn Write + 'a)> {
        match self.output.as_mut()? {
            Output::Borrowed(stream) => Some(&mut **stream),
            Output::Stream(stream) => Some(&mut **stream),
            Output::BufferedFile(writer) => Some(&mut **writer),
            Output::File(file) => Some(file),
        }
    }

    pub fn setInputFileName(&mut self, name: Option<&str>) {
        self.input_name = name.map(str::to_owned);
    }

    pub fn setOutputFileName(&mut self, name: Option<&str>) {
        self.output_name = name.map(str::to_owned);
    }

    pub fn getInputFileName(&self) -> Option<&str> {
        self.input_name.as_deref()
    }

    pub fn getOutputFileName(&self) -> Option<&str> {
        self.output_name.as_deref()
    }

    pub fn isWriting(&self) -> bool {
        self.writing
    }

    pub(in crate::htsjdk::samtools) fn borrowed_write_error(error: io::Error) -> io::Error {
        let mut dest = io::sink();
        let codec = BinaryCodec::borrowed_writer(&mut dest);
        io_failure(codec.diagnostic("Write error"), error)
    }
    fn diagnostic(&self, message: &str) -> String {
        let (mode, name) = if self.writing {
            ("write", self.getOutputFileName())
        } else {
            ("read", self.getInputFileName())
        };
        let source = match name {
            Some(name) => format!("file: {name}"),
            None => "streamed file (filename not available)".to_owned(),
        };
        format!("{message}; BinaryCodec in {mode}mode; {source}")
    }

    // A short header, a truncated BGZF body and logical EOF can all have
    // ErrorKind::UnexpectedEof. The typed error preserves the Java distinction.
    pub(crate) fn read_exception_class(error: &io::Error) -> Option<&'static str> {
        let cause = error.get_ref()?;
        if let Some(e) = cause.downcast_ref::<FileTruncatedException>() {
            return Some(e.getClassName());
        }
        if let Some(e) = cause.downcast_ref::<SAMFormatException>() {
            return Some(e.getClassName());
        }
        if let Some(e) = cause.downcast_ref::<RuntimeIOException>() {
            return Some(e.getClassName());
        }
        if super::BlockGunzipper::intel_error_message(error).is_some() {
            return Some("java.lang.RuntimeException");
        }
        // Opening a subsequent htsget block may throw a runtime exception.
        // Only checked IOExceptions are wrapped with the codec diagnostic.
        if let Some(e) = cause.downcast_ref::<super::htsget::HtsgetResponseError>() {
            let class = e.className();
            return (class != "java.io.IOException").then_some(class);
        }
        cause
            .downcast_ref::<RuntimeEOFException>()
            .map(|e| e.getClassName())
    }

    fn read_failure(&self, error: io::Error) -> io::Error {
        // BinaryCodec.readBytesOrFewer only wraps checked IOExceptions.
        if Self::read_exception_class(&error).is_some() {
            return error;
        }
        io_failure(self.diagnostic("Read error"), error)
    }

    fn eof(&self, message: &str) -> io::Error {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            RuntimeEOFException::withMessage(self.diagnostic(message)),
        )
    }

    fn truncated(&self, expected: usize, received: usize) -> io::Error {
        self.eof(&format!(
            "Premature EOF. Expected {expected} but only received {received}"
        ))
    }

    fn require_read(&self) -> io::Result<()> {
        if self.writing {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Calling read method on BinaryCodec open for write.",
            ));
        }
        Ok(())
    }

    fn require_write(&self) -> io::Result<()> {
        if !self.writing {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Calling write method on BinaryCodec open for read.",
            ));
        }
        Ok(())
    }

    pub fn writeByte(&mut self, value: impl Into<i32>) -> io::Result<()> {
        self.write_primitive([value.into() as u8], 1)
    }

    fn write_primitive<const N: usize>(&mut self, bytes: [u8; N], width: usize) -> io::Result<()> {
        // Unsigned writes put the wider value and emit only the low bytes.
        self.primitive[..N].copy_from_slice(&bytes);
        if self.writing {
            if let Some(Output::BufferedFile(writer)) = self.output.as_mut() {
                return writer
                    .write_all(&bytes[..width])
                    .map_err(|e| io_failure(self.diagnostic("Write error"), e));
            }
        }
        self.writeBytes(&bytes[..width])
    }

    pub fn writeBytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.require_write()?;
        let result = self.getOutputStream().ok_or_else(closed).and_then(|w| {
            // Write::write_all skips empty buffers. Java still delegates
            // a zero-length write, and the stream may reject it.
            if bytes.is_empty() {
                w.write(bytes).map(|_| ())
            } else {
                w.write_all(bytes)
            }
        });
        result.map_err(|e| io_failure(self.diagnostic("Write error"), e))
    }

    pub fn writeBytesRange(&mut self, bytes: &[u8], offset: i32, length: i32) -> io::Result<()> {
        self.require_write()?;
        let range = checked_range(bytes.len(), offset, length)?;
        self.writeBytes(&bytes[range])
    }

    pub fn writeInt(&mut self, value: i32) -> io::Result<()> {
        self.write_primitive(value.to_le_bytes(), 4)
    }

    pub fn writeDouble(&mut self, value: f64) -> io::Result<()> {
        self.write_primitive(value.to_le_bytes(), 8)
    }

    pub fn writeLong(&mut self, value: i64) -> io::Result<()> {
        self.write_primitive(value.to_le_bytes(), 8)
    }

    pub fn writeShort(&mut self, value: i16) -> io::Result<()> {
        self.write_primitive(value.to_le_bytes(), 2)
    }

    pub fn writeFloat(&mut self, value: f32) -> io::Result<()> {
        self.write_primitive(value.to_le_bytes(), 4)
    }

    pub fn writeBoolean(&mut self, value: bool) -> io::Result<()> {
        self.writeByte(u8::from(value))
    }

    /// Write one low byte per UTF-16 unit. A requested length prefix includes
    /// the terminator if append_null is set.
    pub fn writeString(
        &mut self,
        value: &str,
        write_length: bool,
        append_null: bool,
    ) -> io::Result<()> {
        // ASCII already has exactly one low byte per Java char.
        let encoded;
        let bytes = if value.is_ascii() {
            value.as_bytes()
        } else {
            encoded = value.encode_utf16().map(|ch| ch as u8).collect::<Vec<_>>();
            encoded.as_slice()
        };
        if write_length {
            let n = java_length(bytes.len())?;
            self.writeInt(n.wrapping_add(i32::from(append_null)))?;
        }
        self.writeBytes(bytes)?;
        if append_null {
            self.writeBytes(&[0])?;
        }
        Ok(())
    }

    pub fn writeUByte(&mut self, value: i16) -> io::Result<()> {
        check_unsigned(
            i64::from(value),
            Self::MAX_UBYTE,
            "to large to be written as ubyte.",
        )?;
        self.write_primitive(value.to_le_bytes(), 1)
    }

    pub fn writeUShort(&mut self, value: i32) -> io::Result<()> {
        check_unsigned(
            i64::from(value),
            Self::MAX_USHORT,
            "too large to be written as ushort.",
        )?;
        self.write_primitive(value.to_le_bytes(), 2)
    }

    pub fn writeUInt(&mut self, value: i64) -> io::Result<()> {
        check_unsigned(value, Self::MAX_UINT, "to large to be written as uint.")?;
        self.write_primitive(value.to_le_bytes(), 4)
    }

    /// One call to the supplied stream. Zero bytes from a nonempty request
    /// indicate EOF and map to Java's -1.
    pub fn readBytesOrFewer(
        &mut self,
        buffer: &mut [u8],
        offset: i32,
        length: i32,
    ) -> io::Result<i32> {
        self.require_read()?;
        if length == 0 {
            return Ok(0);
        }
        if let Some(Input::Cram(reader)) = self.input.as_mut() {
            return reader
                .0
                .read_range(buffer, offset, length)
                .map_err(|e| self.read_failure(e));
        }
        let range = checked_range(buffer.len(), offset, length)?;
        let bytes = &mut buffer[range];
        loop {
            let result = self
                .getInputStream()
                .ok_or_else(closed)
                .and_then(|r| r.read(bytes));
            match result {
                Ok(0) => return Ok(-1),
                Ok(n) => return Ok(n as i32),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(self.read_failure(e)),
            }
        }
    }

    pub fn readBytes(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        let length = java_length(buffer.len())?;
        self.readBytesRange(buffer, 0, length)
    }

    pub fn readBytesRange(
        &mut self,
        buffer: &mut [u8],
        offset: i32,
        length: i32,
    ) -> io::Result<()> {
        let mut received = 0;
        loop {
            let n =
                self.readBytesOrFewer(buffer, offset.wrapping_add(received), length - received)?;
            if n < 0 {
                return Err(self.truncated(length as usize, received as usize));
            }
            received += n;
            if received >= length {
                return Ok(());
            }
        }
    }

    pub fn readByte(&mut self) -> io::Result<i8> {
        self.require_read()?;
        if let Some(Input::Cram(reader)) = self.input.as_mut() {
            let byte = reader.0.read_byte().map_err(|e| self.read_failure(e))?;
            if byte == -1 {
                return Err(self.eof("Premature EOF"));
            }
            return Ok(byte as i8);
        }
        let mut byte = [0];
        if self.readBytesOrFewer(&mut byte, 0, 1)? < 0 {
            return Err(self.eof("Premature EOF"));
        }
        Ok(byte[0] as i8)
    }

    pub fn knownAtEof(&self) -> io::Result<bool> {
        if self.writing {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Calling knownAtEof method on BinaryCodec open for write.",
            ));
        }
        Ok(matches!(&self.input, Some(Input::Bytes(data)) if data.is_empty()))
    }

    /// Decode bytes as unsigned characters. Grow only as input is received,
    /// including when an invalid length prefix precedes a short stream.
    pub fn readString(&mut self, length: i32) -> io::Result<String> {
        self.require_read()?;
        if length < 0 {
            return Err(range_error(16, 0, length));
        }
        if length as usize <= self.scratch.len() {
            let mut scratch = self.scratch;
            let result = self.readBytesRange(&mut scratch, 0, length);
            self.scratch = scratch;
            result?;
            return Ok(scratch[..length as usize]
                .iter()
                .copied()
                .map(char::from)
                .collect());
        }
        let mut scratch = [0; 4096];
        if length as usize <= scratch.len() {
            let width = length as usize;
            self.readBytesRange(&mut scratch[..width], 0, length)?;
            return Ok(scratch[..length as usize]
                .iter()
                .copied()
                .map(char::from)
                .collect());
        }
        let mut text = String::new();
        let mut received = 0;
        while received < length {
            let count = (length - received).min(scratch.len() as i32);
            let n = self.readBytesOrFewer(&mut scratch, 0, count)?;
            if n < 0 {
                return Err(self.truncated(length as usize, received as usize));
            }
            text.extend(scratch[..n as usize].iter().copied().map(char::from));
            received += n;
        }
        Ok(text)
    }

    pub fn readNullTerminatedString(&mut self) -> io::Result<String> {
        StringUtil::readNullTerminatedString(&mut SingleByteReader(self))
    }

    pub fn readLengthAndString(&mut self, devour_null: bool) -> io::Result<String> {
        let mut length = self.readInt()?;
        if devour_null {
            length = length.wrapping_sub(1);
        }
        let text = self.readString(length)?;
        if devour_null {
            // HTSJDK discards the final byte without checking its value.
            self.readByte()?;
        }
        Ok(text)
    }

    fn read_array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        // HTSJDK fills the prefix of an eight-byte primitive buffer, even
        // for the one-byte unsigned read. This is a ranged read, not read().
        // A primitive already in the file buffer needs no range loop or
        // dynamic dispatch. Crossing a buffer boundary still takes the usual
        // path so partial reads produce identical diagnostics and state.
        if !self.writing {
            if let Some(Input::BufferedFile(reader)) = self.input.as_mut() {
                if let Some(&bytes) = reader.buffer().first_chunk::<N>() {
                    reader.consume(N);
                    self.primitive[..N].copy_from_slice(&bytes);
                    return Ok(bytes);
                }
            }
        }
        let mut bytes = self.primitive;
        let result = self.readBytesRange(&mut bytes, 0, N as i32);
        self.primitive = bytes;
        result?;
        Ok(std::array::from_fn(|i| bytes[i]))
    }

    pub fn readInt(&mut self) -> io::Result<i32> {
        Ok(i32::from_le_bytes(self.read_array()?))
    }

    pub fn readDouble(&mut self) -> io::Result<f64> {
        Ok(f64::from_le_bytes(self.read_array()?))
    }

    pub fn readLong(&mut self) -> io::Result<i64> {
        Ok(i64::from_le_bytes(self.read_array()?))
    }

    pub fn readShort(&mut self) -> io::Result<i16> {
        Ok(i16::from_le_bytes(self.read_array()?))
    }

    pub fn readFloat(&mut self) -> io::Result<f32> {
        Ok(f32::from_le_bytes(self.read_array()?))
    }

    pub fn readBoolean(&mut self) -> io::Result<bool> {
        Ok(self.readByte()? == 1)
    }

    pub fn readUByte(&mut self) -> io::Result<i16> {
        let value = u8::from_le_bytes(self.read_array()?);
        self.primitive[1..2].fill(0);
        Ok(i16::from(value))
    }

    pub fn readUShort(&mut self) -> io::Result<i32> {
        let value = u16::from_le_bytes(self.read_array()?);
        self.primitive[2..4].fill(0);
        Ok(i32::from(value))
    }

    pub fn readUInt(&mut self) -> io::Result<i64> {
        let value = u32::from_le_bytes(self.read_array()?);
        self.primitive[4..8].fill(0);
        Ok(i64::from(value))
    }

    /// Flush and release the active stream. Java-aware inputs receive their
    /// close callback. Byte-array input retains its cursor after close.
    pub fn close(&mut self) -> io::Result<()> {
        if self.writing {
            if let Some(writer) = self.output.as_mut() {
                match writer {
                    Output::Borrowed(stream) => stream.flush(),
                    Output::Stream(stream) => stream.flush(),
                    Output::BufferedFile(writer) => writer.flush(),
                    Output::File(file) => file.close(),
                }
                .map_err(|e| io_failure(e.to_string(), e))?;
                self.output = None;
            }
        } else if let Some(Input::Cram(reader)) = self.input.as_mut() {
            reader
                .0
                .close_input()
                .map_err(|e| io_failure(e.to_string(), e))?;
        } else if matches!(
            self.input,
            Some(Input::Stream(_) | Input::Borrowed(_) | Input::BufferedFile(_))
        ) {
            self.input = None;
        }
        Ok(())
    }
}

// Preserve the readByte EOF diagnostic through the shared string decoder.
struct SingleByteReader<'s, 'a>(&'s mut BinaryCodec<'a>);

impl Read for SingleByteReader<'_, '_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some(first) = buffer.first_mut() else {
            return Ok(0);
        };
        *first = self.0.readByte()? as u8;
        Ok(1)
    }
}

fn java_length(length: usize) -> io::Result<i32> {
    i32::try_from(length)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "integer overflow"))
}

fn range_error(size: usize, offset: i32, length: i32) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("Range [{offset}, {offset} + {length}) out of bounds for length {size}"),
    )
}

fn checked_range(size: usize, offset: i32, length: i32) -> io::Result<std::ops::Range<usize>> {
    let end = i64::from(offset) + i64::from(length);
    if offset < 0 || length < 0 || end as u64 > size as u64 {
        return Err(range_error(size, offset, length));
    }
    Ok(offset as usize..end as usize)
}

fn check_unsigned(value: i64, maximum: i64, suffix: &str) -> io::Result<()> {
    let reason = if value < 0 {
        format!("Negative value ({value}) passed to unsigned writing method.")
    } else if value > maximum {
        format!("Value ({value}) {suffix}")
    } else {
        return Ok(());
    };
    Err(io::Error::new(io::ErrorKind::InvalidInput, reason))
}

fn io_failure(message: String, cause: io::Error) -> io::Error {
    io::Error::new(
        cause.kind(),
        RuntimeIOException::withMessageAndCause(message, cause),
    )
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed")
}
