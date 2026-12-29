/*
 * The MIT License (MIT)
 *
 * Copyright (c) 2016-2023 Intel Corporation
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 *
 * The decoding rules follow igzip of the Intel Intelligent Storage Acceleration
 * Library, Copyright (c) 2011-2016 Intel Corporation. See LICENSES/ISA-L.txt.
 *
 * Huffman::decode follows decode() of puff.c, version 2.3, in contrib/puff of
 * zlib, Copyright (C) 2002-2013 Mark Adler. It is translated to Rust and changed:
 * it takes the bits from an integer and returns the length of the code. See
 * LICENSES/puff.txt.
 */

//! What the inflater of the Intel Genomics Kernel Library 0.8.11 makes of one
//! raw DEFLATE member. BlockGunzipper decodes with libdeflate and asks this
//! decoder only about members that are damaged or have a wrong ISIZE, so it is
//! written for the outcome and not for speed.
//!
//! These rules of igzip differ from other decoders and are visible:
//! - The first 64 KiB go to an internal buffer. An error there is reported
//!   even if it lies behind the requested length.
//! - Input that ends early is no error. The bytes decoded so far count.
//! - Up to three literals are decoded with one table lookup. If the input ends
//!   within such a group, none of its literals is delivered.
//! - Incomplete Huffman codes are accepted until an unassigned code occurs.
use std::fmt;

/// Messages of the RuntimeException thrown by IntelInflater.inflateNative.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Invalid {
    Block,
    Symbol,
    Lookback,
}
impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Block => "Invalid deflate block found.",
            Self::Symbol => "Invalid deflate symbol found.",
            Self::Lookback => "Invalid lookback distance found.",
        })
    }
}

/// Why decoding pauses without an error.
enum Stop {
    Invalid(Invalid),
    EndInput,
    OutOverflow,
}
impl From<Invalid> for Stop {
    fn from(e: Invalid) -> Self {
        Self::Invalid(e)
    }
}
type Step<T> = Result<T, Stop>;

/// Output kept inside igzip before the caller's buffer is filled.
const INTERNAL_BUFFER: usize = 2 * 32 * 1024;
const LOOKUP_BITS: u32 = 12;
const LITERALS: usize = 257;
const LITERAL_LENGTH_CODES: usize = 286;
const DISTANCE_CODES: usize = 30;
const END_OF_BLOCK: u16 = 256;
/// A length code and its extra bits decode to the match length plus this.
const LENGTH_OFFSET: u16 = 254;
const LONGEST_MATCH: u16 = 258 + LENGTH_OFFSET;
/// The table-driven loop runs while this much input and output remains.
const INPUT_SLOP: usize = 8;
const OUTPUT_SLOP: usize = 16 + 258;

const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const LENGTH_START: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const DISTANCE_START: [usize; DISTANCE_CODES] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Header of the default Huffman tables that igzip writes at level 1. It has
/// prebuilt decoding tables, which always join literals.
const DEFAULT_HEADER: [u8; 109] = [
    0xed, 0xf9, 0x09, 0x60, 0x54, 0xd5, 0xf9, 0x37, 0x00, 0x9f, 0x90, 0x04, 0xc8, 0x40, 0x00, 0x77,
    0xdb, 0x5a, 0x38, 0x22, 0x4a, 0xd0, 0xc9, 0x98, 0x15, 0x02, 0x20, 0x24, 0x09, 0x5b, 0x10, 0x20,
    0x12, 0x10, 0x77, 0x39, 0x33, 0xf7, 0xcc, 0xcc, 0x25, 0x77, 0xee, 0x1d, 0xef, 0xbd, 0x37, 0xc3,
    0x50, 0x55, 0x5a, 0x6d, 0xb5, 0xb5, 0xad, 0x76, 0xdf, 0x5b, 0xdb, 0x5a, 0x6b, 0x77, 0xdb, 0xda,
    0xbd, 0x56, 0x84, 0xb6, 0xda, 0x55, 0xbb, 0xef, 0x2d, 0x56, 0x5b, 0xed, 0x2a, 0x56, 0xdb, 0x62,
    0x8b, 0xe4, 0xfb, 0x7e, 0xcf, 0x39, 0x77, 0xe6, 0x24, 0x09, 0xae, 0xfd, 0xbf, 0xef, 0xff, 0xfd,
    0xbe, 0x22, 0x92, 0xdc, 0x7b, 0xcf, 0x79, 0xce, 0xb3, 0x9f, 0xdf, 0xf3, 0x3c,
];

/// Canonical code, possibly incomplete.
#[derive(Default)]
struct Huffman {
    count: [u32; 16],
    symbols: Vec<u16>,
}
impl Huffman {
    fn new(lengths: &[u8]) -> Result<Self, Invalid> {
        let mut code = Self::default();
        for n in 1..16 {
            let before = code.symbols.len();
            code.symbols
                .extend((0..).zip(lengths).filter(|p| *p.1 == n).map(|p| p.0));
            code.count[usize::from(n)] = (code.symbols.len() - before) as u32;
        }
        let used: u32 = (1..16).map(|n| code.count[n] << (15 - n)).sum();
        if used > 1 << 15 {
            return Err(Invalid::Block);
        }
        Ok(code)
    }
    /// Symbol and code length at the low end of `bits`. None for a code that
    /// is not assigned.
    fn decode(&self, mut bits: u64) -> Option<(u16, u32)> {
        let (mut code, mut first, mut index) = (0, 0, 0);
        for n in 1..16 {
            code |= (bits & 1) as u32;
            bits >>= 1;
            let count = self.count[n];
            if code < first + count {
                return Some((self.symbols[(index + code - first) as usize], n as u32));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
    /// A literal, the end of a block, or a length code with its extra bits.
    fn literal_or_length(&self, bits: u64) -> Option<(u16, u32)> {
        let (symbol, n) = self.decode(bits)?;
        let Some(i) = usize::from(symbol).checked_sub(LITERALS) else {
            return Some((symbol, n));
        };
        // The fixed code reserves 286 and 287 without assigning them.
        let extra = u32::from(*LENGTH_EXTRA.get(i)?);
        let value = (bits >> n) as u16 & ((1 << extra) - 1);
        Some((LENGTH_START[i] + LENGTH_OFFSET + value, n + extra))
    }
}

/// Symbols delivered by one lookup. All but the last one are literals.
struct Group {
    symbols: [u16; 3],
    count: usize,
}

#[derive(Clone, Copy)]
enum State {
    Header,
    Stored(usize),
    Coded,
    Done,
}

struct Decoder<'a> {
    input: &'a [u8],
    /// Position of the next bit. It passes the end when a code is cut off.
    bit: usize,
    /// Bytes moved to the 64-bit input register. The rest of the input decides
    /// how many literals of a last block are joined.
    loaded: usize,
    last: bool,
    state: State,
    literals: Huffman,
    distances: Huffman,
    /// Most symbols in a group.
    join: usize,
    out: Vec<u8>,
    limit: usize,
    /// Decoded data behind the limit: literals, then the rest of a match.
    more_literals: Vec<u8>,
    more_match: Option<(usize, usize)>,
}

/// At least 57 bits from a position on, with zeros behind the end of the input.
fn peek(input: &[u8], bit: usize) -> u64 {
    let rest = &input[(bit / 8).min(input.len())..];
    let bytes = rest.first_chunk().copied().unwrap_or_else(|| {
        let mut bytes = [0; 8];
        bytes[..rest.len()].copy_from_slice(rest);
        bytes
    });
    u64::from_le_bytes(bytes) >> (bit % 8)
}

impl Decoder<'_> {
    fn exhausted(&self) -> bool {
        self.bit > self.input.len() * 8
    }
    fn peek(&self) -> u64 {
        peek(self.input, self.bit)
    }
    fn load(&mut self) {
        while self.loaded < self.input.len() && self.loaded * 8 < self.bit + 57 {
            self.loaded += 1;
        }
    }
    fn take(&mut self, n: u32) -> usize {
        self.load();
        let value = self.peek() & ((1 << n) - 1);
        self.bit += n as usize;
        value as usize
    }

    fn header(&mut self) -> Step<()> {
        self.last = self.take(1) == 1;
        let kind = self.take(2);
        if self.exhausted() {
            return Err(Stop::EndInput);
        }
        match kind {
            0 => {
                if self.input.len() * 8 - self.bit < 32 {
                    return Err(Stop::EndInput);
                }
                self.bit = self.bit.next_multiple_of(8);
                let length = self.take(16);
                if length != !self.take(16) & 0xffff {
                    return Err(Invalid::Block.into());
                }
                self.state = State::Stored(length);
            }
            1 => {
                let mut lengths = [8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                self.literals = Huffman::new(&lengths)?;
                self.distances = Huffman::new(&[5; 32])?;
                self.join = 1;
                self.state = State::Coded;
            }
            2 => {
                self.dynamic_header()?;
                self.state = State::Coded;
            }
            _ => return Err(Invalid::Block.into()),
        }
        Ok(())
    }

    fn has_default_header(&self) -> bool {
        let start = self.bit - 3;
        start.is_multiple_of(8)
            && self.input[start / 8] >> 3 == DEFAULT_HEADER[0] >> 3
            && self.input[start / 8 + 1..].starts_with(&DEFAULT_HEADER[1..])
    }

    fn dynamic_header(&mut self) -> Step<()> {
        let ahead = self.input.len() - self.loaded;
        self.join = match ahead {
            _ if ahead > DEFAULT_HEADER.len() + 8 && self.has_default_header() => 3,
            0..=2048 if self.last => 1,
            0..=4096 if self.last => 2,
            _ => 3,
        };
        if self.input.len() * 8 - self.bit < 14 {
            return Err(Stop::EndInput);
        }
        let literals = LITERALS + self.take(5);
        let distances = 1 + self.take(5);
        let count = 4 + self.take(4);
        if literals > LITERAL_LENGTH_CODES || distances > DISTANCE_CODES {
            return Err(Invalid::Block.into());
        }
        let mut lengths = [0; CODE_LENGTH_ORDER.len()];
        for &symbol in &CODE_LENGTH_ORDER[..count] {
            lengths[symbol] = self.take(3) as u8;
        }
        if self.exhausted() {
            return Err(Stop::EndInput);
        }
        let code = Huffman::new(&lengths)?;
        if code.symbols.is_empty() {
            return Err(Invalid::Block.into());
        }

        // The distance lengths start at a fixed place behind the literals.
        // A run of zeros may pass the end of either table.
        const DISTANCES: usize = LITERAL_LENGTH_CODES;
        let end = DISTANCES + distances;
        let mut lengths = [0u8; DISTANCES + DISTANCE_CODES + 138];
        let mut at = 0;
        while at < end {
            let symbol = code.decode(self.peek());
            self.bit += symbol.map_or(0, |s| s.1 as usize);
            if self.exhausted() {
                return Err(if at > 256 && lengths[256] == 0 {
                    Invalid::Block.into()
                } else {
                    Stop::EndInput
                });
            }
            let (value, run) = match symbol {
                Some((n @ 0..=15, _)) => (n as u8, 1),
                Some((16, _)) => {
                    let run = 3 + self.take(2);
                    if at + run > end || at == 0 {
                        return Err(Invalid::Block.into());
                    }
                    (lengths[at - 1], run)
                }
                Some((17, _)) => (0, 3 + self.take(3)),
                Some((18, _)) => (0, 11 + self.take(7)),
                _ => return Err(Invalid::Block.into()),
            };
            for _ in 0..run {
                if at == literals {
                    at = DISTANCES;
                }
                lengths[at] = value;
                at += 1;
            }
        }
        if at > end || lengths[256] == 0 {
            return Err(Invalid::Block.into());
        }
        if self.exhausted() {
            return Err(Stop::EndInput);
        }
        self.distances = Huffman::new(&lengths[DISTANCES..DISTANCES + DISTANCE_CODES])?;
        self.literals = Huffman::new(&lengths[..LITERAL_LENGTH_CODES])?;
        Ok(())
    }

    fn end_block(&mut self) {
        self.state = if self.last {
            State::Done
        } else {
            State::Header
        };
    }

    fn stored(&mut self, length: usize) -> Step<()> {
        let start = self.bit / 8;
        let n = length
            .min(self.limit - self.out.len())
            .min(self.input.len() - start);
        self.out.extend_from_slice(&self.input[start..start + n]);
        self.bit += n * 8;
        self.loaded = self.loaded.max(start + n);
        if n < length {
            self.state = State::Stored(length - n);
        } else {
            self.end_block();
        }
        if start + n == self.input.len() && !matches!(self.state, State::Done) {
            return Err(Stop::EndInput);
        }
        if self.out.len() == self.limit && n < length {
            return Err(Stop::OutOverflow);
        }
        Ok(())
    }

    fn group(&mut self) -> Result<Group, Invalid> {
        let bits = self.peek();
        let (symbol, mut used) = self
            .literals
            .literal_or_length(bits)
            .ok_or(Invalid::Symbol)?;
        let mut group = Group {
            symbols: [symbol, 0, 0],
            count: 1,
        };
        while group.count < self.join && group.symbols[group.count - 1] < END_OF_BLOCK {
            match self.literals.literal_or_length(bits >> used) {
                // A third symbol has to fit in nine bits.
                Some((LONGEST_MATCH, _)) if group.count == 2 => break,
                Some((symbol, n)) if used + n <= LOOKUP_BITS => {
                    group.symbols[group.count] = symbol;
                    group.count += 1;
                    used += n;
                }
                _ => break,
            }
        }
        self.bit += used as usize;
        Ok(group)
    }

    fn copy_match(&mut self, length: usize) -> Step<()> {
        let (symbol, n) = self.distances.decode(self.peek()).ok_or(Invalid::Symbol)?;
        self.bit += n as usize;
        let symbol = usize::from(symbol);
        if symbol >= DISTANCE_CODES {
            return Err(if self.exhausted() {
                Stop::EndInput
            } else {
                Invalid::Symbol.into()
            });
        }
        let extra = (symbol / 2).saturating_sub(1) as u32;
        let distance = DISTANCE_START[symbol] + self.take(extra);
        if self.exhausted() {
            return Err(Stop::EndInput);
        }
        if distance > self.out.len() {
            return Err(Invalid::Lookback.into());
        }
        let n = length.min(self.limit - self.out.len());
        self.repeat(distance, n);
        if n < length {
            self.more_match = Some((distance, length - n));
            return Err(Stop::OutOverflow);
        }
        Ok(())
    }
    fn repeat(&mut self, distance: usize, length: usize) {
        for _ in 0..length {
            self.out.push(self.out[self.out.len() - distance]);
        }
    }

    /// The table-driven loop is behind a match before it looks at the distance. There stands the
    /// symbol of the length, and zeros as long as no block was decoded before.
    fn skip_match(&mut self, symbol: u16) {
        let start = self.out.len();
        self.out.extend(symbol.to_le_bytes());
        self.out
            .resize(start + usize::from(symbol - LENGTH_OFFSET), 0);
    }

    fn coded(&mut self) -> Step<()> {
        if self.input.len() - self.loaded >= INPUT_SLOP {
            self.load();
        }
        while self.input.len() - self.loaded >= INPUT_SLOP
            && self.limit - self.out.len() >= OUTPUT_SLOP
        {
            let group = self.group()?;
            let last = group.symbols[group.count - 1];
            let literals = group.count - usize::from(last >= END_OF_BLOCK);
            self.out
                .extend(group.symbols[..literals].iter().map(|s| *s as u8));
            if last == END_OF_BLOCK {
                self.end_block();
                return Ok(());
            }
            self.load();
            if last > END_OF_BLOCK {
                let result = self.copy_match(usize::from(last - LENGTH_OFFSET));
                if let Err(Stop::Invalid(_)) = result {
                    self.skip_match(last);
                }
                result?;
            }
        }
        loop {
            self.load();
            let (bit, length) = (self.bit, self.out.len());
            let result = self.careful_group();
            if let Err(Stop::EndInput) = result {
                self.bit = bit;
                self.out.truncate(length);
                self.more_literals.clear();
            }
            if result? {
                return Ok(());
            }
        }
    }

    /// Decode one group near the end of the input or output. True at the end
    /// of the block.
    fn careful_group(&mut self) -> Step<bool> {
        let group = self.group()?;
        if self.exhausted() {
            return Err(Stop::EndInput);
        }
        let last = group.symbols[group.count - 1];
        let literals = group.count - usize::from(last >= END_OF_BLOCK);
        let room = literals.min(self.limit - self.out.len());
        let bytes = group.symbols.map(|s| s as u8);
        self.out.extend_from_slice(&bytes[..room]);
        self.more_literals.extend_from_slice(&bytes[room..literals]);
        if last == END_OF_BLOCK {
            self.end_block();
        } else if last > END_OF_BLOCK {
            // The distance is checked against the delivered output alone.
            self.copy_match(usize::from(last - LENGTH_OFFSET))?;
        }
        if room < literals {
            return Err(Stop::OutOverflow);
        }
        Ok(last == END_OF_BLOCK)
    }

    /// Decode blocks until the output is full, the input is used up or the
    /// last block ends.
    fn run(&mut self, limit: usize) -> Result<(), Invalid> {
        self.limit = limit;
        loop {
            let step = match self.state {
                State::Done => return Ok(()),
                State::Header => {
                    let bit = self.bit;
                    let result = self.header();
                    if let Err(Stop::EndInput) = result {
                        self.bit = bit;
                    }
                    result
                }
                State::Stored(length) => self.stored(length),
                State::Coded => self.coded(),
            };
            match step {
                Ok(()) => {}
                Err(Stop::Invalid(e)) => return Err(e),
                Err(Stop::EndInput | Stop::OutOverflow) => return Ok(()),
            }
        }
    }
}

impl Decoder<'_> {
    fn fill(&mut self, size: usize) -> Result<(), Invalid> {
        self.run(INTERNAL_BUFFER)?;
        let literals = std::mem::take(&mut self.more_literals);
        self.out.extend(literals);
        if let Some((distance, length)) = self.more_match.take() {
            self.repeat(distance, length);
        }
        if self.out.len() <= size {
            self.run(size)?;
        }
        Ok(())
    }
}

/// Bits of a literal or length symbol of the fixed code including its extra
/// bits, by the next nine bits of the input. See [`MATCH`], [`LAST`] and
/// [`RESERVED`] for the two highest bits.
const FIXED: [u8; 512] = {
    let mut table = [0; 512];
    let mut i = 0;
    while i < 512 {
        // The first bit of a code is its highest and the lowest of the input.
        let code = (i as u16).reverse_bits() >> 7;
        table[i] = match code >> 2 {
            0 => LAST,
            // Seven bits: 256 to 279
            n @ 1..=23 => MATCH | (7 + LENGTH_EXTRA[n as usize - 1]),
            // Eight bits: 0 to 143, then 280 to 287
            24..=95 => 8,
            96..=99 => match (code >> 1) - 192 {
                n @ 0..=5 => MATCH | (8 + LENGTH_EXTRA[n as usize + 23]),
                _ => RESERVED,
            },
            // Nine bits: 144 to 255
            _ => 9,
        };
        i += 1;
    }
    table
};
/// A length. The code of the distance follows.
const MATCH: u8 = 0x40;
/// The end of the block.
const LAST: u8 = 0x80;
/// 286 and 287.
const RESERVED: u8 = 0xc0;

/// Members that libdeflate may accept although igzip does not. In blocks with
/// the fixed code it reads the reserved codes 286 and 287 as the longest match
/// and the reserved distances 30 and 31 as distance 29. In the header of other
/// blocks it allows more code lengths than there are symbols. This looks at the
/// blocks up to the first one with a code of its own. It measures the symbols
/// without decoding them, which takes a small part of the time of a decoder.
pub(crate) fn is_stricter(input: &[u8]) -> bool {
    let end = input.len() * 8;
    let mut bit = 0;
    loop {
        let header = peek(input, bit);
        bit += 3;
        match header >> 1 & 3 {
            0 => {
                bit = bit.next_multiple_of(8);
                bit += 32 + 8 * (peek(input, bit) & 0xffff) as usize;
            }
            1 => loop {
                // libdeflate notices a member that is cut off.
                if bit >= end {
                    return false;
                }
                let mut bits = peek(input, bit);
                let mut symbol = FIXED[(bits & 0x1ff) as usize];
                // Four literals take at most 36 of the 57 bits. The rest is
                // enough for a length and the code of its distance.
                for _ in 0..4 {
                    if symbol & RESERVED != 0 {
                        break;
                    }
                    bit += usize::from(symbol);
                    bits >>= symbol;
                    symbol = FIXED[(bits & 0x1ff) as usize];
                }
                let length = usize::from(symbol & !RESERVED);
                match symbol & RESERVED {
                    0 => bit += length,
                    MATCH => {
                        let distance = usize::from(((bits >> length) as u8).reverse_bits() >> 3);
                        if distance >= DISTANCE_CODES {
                            return true;
                        }
                        bit += length + 5 + (distance / 2).saturating_sub(1);
                    }
                    LAST => {
                        bit += 7;
                        break;
                    }
                    _ => return true,
                }
            },
            2 => return header >> 3 & 31 > 29 || header >> 8 & 31 > 29,
            _ => return false,
        }
        if header & 1 == 1 || bit >= end {
            return false;
        }
    }
}

/// Decode for a buffer of `size` bytes. A result that is shorter means that
/// the input ended early. With an error comes what the buffer has got by then.
pub(crate) fn inflate(input: &[u8], size: usize) -> Result<Vec<u8>, (Invalid, Vec<u8>)> {
    let mut decoder = Decoder {
        input,
        bit: 0,
        loaded: 0,
        last: false,
        state: State::Header,
        literals: Huffman::default(),
        distances: Huffman::default(),
        join: 1,
        out: Vec::new(),
        limit: 0,
        more_literals: Vec::new(),
        more_match: None,
    };
    let result = decoder.fill(size);
    decoder.out.truncate(size);
    match result {
        Ok(()) => Ok(decoder.out),
        Err(e) => Err((e, decoder.out)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_literal_tree_keeps_assigned_codes() {
        // Dynamic block with A = 00 and end-of-block = 01.
        let mut raw = [0; 41];
        raw[..4].copy_from_slice(&[5, 128, 1, 4]);
        raw[7] = 64;
        raw[16] = 4;
        raw[40] = 66;
        assert_eq!(inflate(&raw, 2).unwrap(), b"A");
        assert_eq!(inflate(&raw, 0).unwrap(), b"");
        assert!(Huffman::new(&[1, 1, 1]).is_err());
    }

    #[test]
    fn invalid_distance_is_detected_even_without_destination_space() {
        // Fixed block starting with a copy before the first literal.
        for size in [0, 1, 32] {
            let (error, bytes) = inflate(&[3, 2, 0], size).unwrap_err();
            assert_eq!(bytes, b"");
            assert_eq!(error.to_string(), "Invalid lookback distance found.");
        }
    }

    #[test]
    fn stored_and_overlapping_copies_respect_the_prefix_limit() {
        for (raw, plain) in [
            (&[1, 3, 0, 252, 255, 65, 66, 67][..], &b"ABC"[..]),
            (&[115, 4, 2, 0][..], &b"AAAA"[..]),
        ] {
            for n in 0..=plain.len() + 1 {
                let end = n.min(plain.len());
                assert_eq!(inflate(raw, n).unwrap(), &plain[..end]);
            }
        }
        assert_eq!(inflate(&[1, 3, 0, 252, 255, 65], 4).unwrap(), b"A");
    }
}
