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

//! BAM CIGAR words. The operator occupies the low four bits.
#![allow(non_snake_case)]

use super::{Cigar, CigarElement, CigarOperator};

pub struct BinaryCigarCodec;

/// Byte order of the caller's buffer. BAM records use little endian.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ByteOrder {
    LittleEndian,
    BigEndian,
}

impl BinaryCigarCodec {
    /// Keep the Java int bit pattern even when the top length bit is set.
    pub fn encode(cigar: &Cigar) -> Vec<i32> {
        Self::words(cigar).collect()
    }

    pub(super) fn words(cigar: &Cigar) -> impl Iterator<Item = i32> + '_ {
        cigar
            .iterator()
            .map(|e| (e.getLength() << 4) | e.getOperator().enumToBinary())
    }

    /// Java `decode(int[])`.
    pub fn decode(words: &[i32]) -> Result<Cigar, String> {
        words
            .iter()
            .copied()
            .map(Self::binaryCigarToCigarElement)
            .collect::<Result<Vec<_>, _>>()
            .map(Cigar::fromCigarElements)
    }

    /// Java `decode(ByteBuffer)` for the remaining little-endian BAM bytes.
    pub fn decodeBytes(mut bytes: &[u8]) -> Result<Cigar, String> {
        if let Ok(word) = <[u8; 4]>::try_from(bytes) {
            return Self::binaryCigarToCigarElement(i32::from_le_bytes(word)).map(Cigar::single);
        }
        Self::decodeBuffer(&mut bytes, ByteOrder::LittleEndian)
    }

    /// Java `decode(ByteBuffer)`. Advance the remaining slice after each
    /// complete word, even if its opcode is invalid. Leave a short tail unread.
    pub fn decodeBuffer(bytes: &mut &[u8], order: ByteOrder) -> Result<Cigar, String> {
        let mut result = Cigar::new();
        while !bytes.is_empty() {
            let (chunk, rest) = bytes
                .split_first_chunk::<4>()
                .ok_or_else(|| "BufferUnderflowException".to_owned())?;
            *bytes = rest;
            let word = match order {
                ByteOrder::LittleEndian => i32::from_le_bytes(*chunk),
                ByteOrder::BigEndian => i32::from_be_bytes(*chunk),
            };
            result.add(Self::binaryCigarToCigarElement(word)?);
        }
        Ok(result)
    }

    fn binaryCigarToCigarElement(word: i32) -> Result<CigarElement, String> {
        let length = ((word as u32) >> 4) as i32;
        CigarElement::new(length, CigarOperator::binaryToEnum(word & 15)?)
    }
}
