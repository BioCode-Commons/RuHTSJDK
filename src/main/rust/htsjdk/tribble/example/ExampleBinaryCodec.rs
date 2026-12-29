/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! Example Tribble feature stream with a textual header, modified UTF-8
//! contigs and big-endian 32-bit inclusive coordinates.
#![allow(non_snake_case)]

use crate::htsjdk::{
    samtools::util::Locatable,
    tribble::{
        readers::{AsciiLineReader, PositionalBufferedStream},
        AbstractFeatureReader, AsciiFeatureCodec, BinaryFeatureCodec, FeatureCodec,
        FeatureCodecHeader, FeatureReader, SimpleFeature,
    },
};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

#[derive(Clone, Copy, Default, Debug)]
pub struct ExampleBinaryCodec;

impl ExampleBinaryCodec {
    pub const HEADER_LINE: &'static str = "# BinaryTestFeature";
    pub const fn new() -> Self {
        Self
    }

    pub fn convertToBinaryTest(
        source: impl AsRef<Path>,
        dest: impl AsRef<Path>,
        codec: impl AsciiFeatureCodec,
    ) -> io::Result<()> {
        let path = crate::htsjdk::samtools::util::IOUtil::absolutePath(source)?;
        let mut reader = AbstractFeatureReader::getFeatureReaderWithRequirement(
            &path.to_string_lossy(),
            codec,
            false,
        )?;
        Self::convertToBinaryTestStream(reader.as_mut(), File::create(dest)?)
    }

    pub fn convertToBinaryTestStream<F: FeatureReader + ?Sized>(
        reader: &mut F,
        mut output: impl Write,
    ) -> io::Result<()> {
        writeln!(output, "{}", Self::HEADER_LINE)?;
        for record in reader.iterator()? {
            let record = record?;
            let name = record
                .getContig()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Missing contig"))?;
            write_utf(&mut output, name)?;
            output.write_all(&record.getStart().to_be_bytes())?;
            output.write_all(&record.getEnd().to_be_bytes())?;
        }
        output.flush()?;
        drop(output);
        reader.close()
    }
}

impl FeatureCodec for ExampleBinaryCodec {
    type Record = SimpleFeature;
    type Header = Vec<String>;
    type Source<R: Read> = PositionalBufferedStream<R>;
    type IndexableSource<R: Read> = PositionalBufferedStream<R>;

    fn getFeatureType(&self) -> &'static str {
        "htsjdk.tribble.Feature"
    }
    fn canDecode(&self, _path: &str) -> bool {
        false
    }
}

impl BinaryFeatureCodec for ExampleBinaryCodec {
    fn decodeBinary<R: Read>(
        &mut self,
        stream: &mut PositionalBufferedStream<R>,
    ) -> io::Result<Option<SimpleFeature>> {
        let contig = read_utf(stream)?;
        let mut word = [0u8; 4];
        stream.read_exact(&mut word)?;
        let start = i32::from_be_bytes(word);
        stream.read_exact(&mut word)?;
        Ok(Some(SimpleFeature::new(
            contig.as_str(),
            start,
            i32::from_be_bytes(word),
        )))
    }

    fn readBinaryHeader<R: Read>(
        &mut self,
        stream: &mut PositionalBufferedStream<R>,
    ) -> io::Result<FeatureCodecHeader<Vec<String>>> {
        let mut lines = AsciiLineReader::new(io::empty());
        let mut header = Vec::new();
        let mut end = 0;
        while stream.peek()? == i32::from(b'#') {
            if let Some(line) = lines.readLineFrom(stream)? {
                header.push(line);
            }
            end = stream.getPosition();
        }
        FeatureCodecHeader::new(Some(header), end).map_err(io::Error::other)
    }
}

// DataOutputStream.writeUTF encodes UTF-16 units separately, including the
// two surrogate units of a supplementary character. NUL takes two bytes.
fn write_utf(out: &mut impl Write, text: &str) -> io::Result<()> {
    let mut data = Vec::with_capacity(text.len());
    for unit in text.encode_utf16() {
        match unit {
            1..=127 => data.push(unit as u8),
            0 | 128..=2047 => {
                data.push(0xc0 | (unit >> 6) as u8);
                data.push(0x80 | (unit & 63) as u8);
            }
            _ => {
                data.push(0xe0 | (unit >> 12) as u8);
                data.push(0x80 | ((unit >> 6) & 63) as u8);
                data.push(0x80 | (unit & 63) as u8);
            }
        }
    }
    let len = u16::try_from(data.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("encoded string too long: {} bytes", data.len()),
        )
    })?;
    out.write_all(&len.to_be_bytes())?;
    out.write_all(&data)
}

fn read_utf(input: &mut impl Read) -> io::Result<String> {
    let mut len = [0u8; 2];
    input.read_exact(&mut len)?;
    let mut data = vec![0; u16::from_be_bytes(len) as usize];
    input.read_exact(&mut data)?;
    let mut units = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let (mut unit, n) = match data[i] {
            x @ 0..=127 => (x as u16, 1),
            x @ 192..=223 => (u16::from(x & 31), 2),
            x @ 224..=239 => (u16::from(x & 15), 3),
            _ => return Err(malformed(i)),
        };
        if i + n > data.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "malformed input: partial character at end",
            ));
        }
        for &part in &data[i + 1..i + n] {
            if part & 0xc0 != 0x80 {
                return Err(malformed(i + n - 1));
            }
            unit = unit << 6 | u16::from(part & 63);
        }
        units.push(unit);
        i += n;
    }
    String::from_utf16(&units).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn malformed(offset: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("malformed input around byte {offset}"),
    )
}
