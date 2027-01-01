//! Raw DEFLATE fallback for Picard's Intel mode. Ordinary complete BGZF
//! members take the libdeflate path in BlockGunzipper. GKL 0.8.11 also
//! accepts some incomplete code trees and processes the first 64 KiB
//! internally even when the caller only asks for a shorter prefix.
use std::io;

const HISTORY_PAIR: usize = 2 * 32 * 1024;

#[derive(Debug)]
enum Fault {
    NeedInput,
    Block,
    Symbol,
    Lookback,
}

// GKL throws an unchecked exception for malformed input. Keep its type
// through Read so BinaryCodec can distinguish it from an I/O failure.
#[derive(Debug)]
pub(super) struct InflateError(pub(super) &'static str);

impl std::fmt::Display for InflateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "java.lang.RuntimeException: {}", self.0)
    }
}

impl std::error::Error for InflateError {}

type Result<T> = std::result::Result<T, Fault>;

struct Bits<'a> {
    bytes: &'a [u8],
    word: u32,
    available: usize,
}

impl Bits<'_> {
    fn take(&mut self, count: usize) -> Result<usize> {
        debug_assert!(count <= 16);
        while self.available < count {
            let (&byte, tail) = self.bytes.split_first().ok_or(Fault::NeedInput)?;
            self.bytes = tail;
            self.word |= u32::from(byte) << self.available;
            self.available += 8;
        }
        self.available -= count;
        let value = self.word & ((1 << count) - 1);
        self.word >>= count;
        Ok(value as usize)
    }
}

// Canonical codes ordered by width and then by symbol. A missing code
// matters only if the stream actually uses it. Oversubscription is invalid.
struct Tree {
    counts: [usize; 16],
    symbols: [u16; 288],
}

impl Tree {
    fn new(lengths: &[u8]) -> Result<Self> {
        let mut counts = [0; 16];
        for &width in lengths {
            if width != 0 {
                counts[width as usize] += 1;
            }
        }
        let mut next = [0; 16];
        let mut unused = 1usize;
        for width in 1..16 {
            unused = (2 * unused)
                .checked_sub(counts[width])
                .ok_or(Fault::Block)?;
            next[width] = next[width - 1] + counts[width - 1];
        }
        let mut symbols = [0; 288];
        for (symbol, &width) in lengths.iter().enumerate() {
            if width != 0 {
                let slot = &mut next[width as usize];
                symbols[*slot] = symbol as u16;
                *slot += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn symbol(&self, bits: &mut Bits<'_>) -> Result<usize> {
        let mut offset = 0;
        let mut code = 0;
        for &count in &self.counts[1..] {
            code = (code << 1) | bits.take(1)?;
            if code < count {
                return Ok(self.symbols[offset + code] as usize);
            }
            offset += count;
            code -= count;
        }
        Err(Fault::Symbol)
    }

    fn fixed() -> Result<(Self, Self)> {
        let mut lengths = [8; 288];
        lengths[144..256].fill(9);
        lengths[256..280].fill(7);
        Ok((Self::new(&lengths)?, Self::new(&[5; 32])?))
    }

    fn dynamic(bits: &mut Bits<'_>) -> Result<(Self, Self)> {
        let literals = 257 + bits.take(5)?;
        let distances = 1 + bits.take(5)?;
        let widths = 4 + bits.take(4)?;
        if literals > 286 || distances > 30 {
            return Err(Fault::Block);
        }
        const ORDER: [usize; 19] = [
            16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
        ];
        let mut codes = [0; 19];
        for &i in &ORDER[..widths] {
            codes[i] = bits.take(3)? as u8;
        }
        if codes == [0; 19] {
            return Err(Fault::Block);
        }
        let tree = Self::new(&codes)?;
        let mut lengths = [0; 286 + 30];
        let total = literals + distances;
        let mut pos = 0;
        while pos < total {
            let symbol = match tree.symbol(bits) {
                Err(Fault::Symbol) => return Err(Fault::Block),
                Err(Fault::NeedInput) if pos > 256 && lengths[256] == 0 => {
                    return Err(Fault::Block)
                }
                other => other?,
            };
            let (width, count) = match symbol {
                0..=15 => (symbol as u8, 1),
                16 if pos > 0 => (lengths[pos - 1], 3 + bits.take(2)?),
                17 => (0, 3 + bits.take(3)?),
                18 => (0, 11 + bits.take(7)?),
                _ => return Err(Fault::Block),
            };
            if pos + count > total {
                return Err(Fault::Block);
            }
            lengths[pos..pos + count].fill(width);
            pos += count;
        }
        if lengths[256] == 0 {
            return Err(Fault::Block);
        }
        Ok((
            Self::new(&lengths[..literals])?,
            Self::new(&lengths[literals..total])?,
        ))
    }
}

struct Prefix<'a> {
    output: &'a mut [u8],
    produced: usize,
}

impl Prefix<'_> {
    fn write(&mut self, byte: u8) {
        if let Some(dest) = self.output.get_mut(self.produced) {
            *dest = byte;
        }
        self.produced += 1;
    }

    fn stored(&mut self, bits: &mut Bits<'_>) -> Result<()> {
        bits.take(bits.available % 8)?;
        let n = bits.take(16)?;
        if bits.take(16)? != (n ^ 0xffff) {
            return Err(Fault::Block);
        }
        for _ in 0..n {
            self.write(bits.take(8)? as u8);
        }
        Ok(())
    }

    fn compressed(
        &mut self,
        bits: &mut Bits<'_>,
        (codes, distances): (Tree, Tree),
        limit: usize,
    ) -> Result<()> {
        const LENGTHS: [usize; 29] = [
            3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99,
            115, 131, 163, 195, 227, 258,
        ];
        while self.produced < limit {
            // The fixed reference uses the wide decoder while two input
            // words and one maximum copy plus the vector width fit.
            let wide = bits.bytes.len() >= 16 && limit - self.produced >= 258 + 16;
            let symbol = codes.symbol(bits)?;
            match symbol {
                0..=255 => self.write(symbol as u8),
                256 => break,
                257..=285 => {
                    let extra = if symbol == 285 {
                        0
                    } else {
                        symbol.saturating_sub(261) / 4
                    };
                    let len = LENGTHS[symbol - 257] + bits.take(extra)?;
                    let dist = match distances.symbol(bits)? {
                        n @ 0..=3 => n + 1,
                        n @ 4..=29 => {
                            let extra = n / 2 - 1;
                            ((2 + n % 2) << extra) + 1 + bits.take(extra)?
                        }
                        _ => return Err(Fault::Symbol),
                    };
                    let Some(start) = self.produced.checked_sub(dist) else {
                        if wide {
                            // GKL advances past the pending match before
                            // checking the distance. Copy only the defined
                            // bytes of its length symbol into the prefix.
                            let pending = (len as u64 + 254).to_le_bytes();
                            for &byte in pending.iter().take(len) {
                                self.write(byte);
                            }
                        }
                        return Err(Fault::Lookback);
                    };
                    // Overlapping copies consume the bytes just produced.
                    // Beyond the caller's prefix only distances need validation.
                    let keep = len.min(self.output.len().saturating_sub(self.produced));
                    for i in 0..keep {
                        self.output[self.produced + i] = self.output[start + i];
                    }
                    self.produced += len;
                }
                _ => return Err(Fault::Symbol),
            }
        }
        Ok(())
    }

    fn decode(&mut self, bits: &mut Bits<'_>) -> Result<()> {
        let limit = self.output.len().max(HISTORY_PAIR);
        while self.produced < limit {
            let last = bits.take(1)?;
            match bits.take(2)? {
                0 => self.stored(bits)?,
                1 => self.compressed(bits, Tree::fixed()?, limit)?,
                2 => {
                    let trees = Tree::dynamic(bits)?;
                    self.compressed(bits, trees, limit)?;
                }
                _ => return Err(Fault::Block),
            }
            if last != 0 {
                break;
            }
        }
        Ok(())
    }
}

pub(super) fn inflate(
    input: &[u8],
    output: &mut [u8],
) -> std::result::Result<usize, (usize, io::Error)> {
    let mut bits = Bits {
        bytes: input,
        word: 0,
        available: 0,
    };
    let mut prefix = Prefix {
        output,
        produced: 0,
    };
    let message = match prefix.decode(&mut bits) {
        Ok(()) | Err(Fault::NeedInput) => return Ok(prefix.produced.min(prefix.output.len())),
        Err(Fault::Block) => "Invalid deflate block found.",
        Err(Fault::Symbol) => "Invalid deflate symbol found.",
        Err(Fault::Lookback) => "Invalid lookback distance found.",
    };
    Err((
        prefix.produced.min(prefix.output.len()),
        io::Error::new(io::ErrorKind::InvalidData, InflateError(message)),
    ))
}

#[cfg(test)]
mod tests {
    use super::{inflate, Tree};

    #[test]
    fn incomplete_literal_tree_keeps_assigned_codes() {
        // Dynamic block with A = 00 and end-of-block = 01.
        let mut raw = [0; 41];
        raw[..4].copy_from_slice(&[5, 128, 1, 4]);
        raw[7] = 64;
        raw[16] = 4;
        raw[40] = 66;
        let mut out = [0xcc; 2];
        assert_eq!(inflate(&raw, &mut out).unwrap(), 1);
        assert_eq!(out, [b'A', 0xcc]);
        assert_eq!(inflate(&raw, &mut []).unwrap(), 0);
        assert!(Tree::new(&[1, 1, 1]).is_err());
    }

    #[test]
    fn invalid_distance_is_detected_even_without_destination_space() {
        // Fixed block starting with a copy before the first literal.
        for size in [0, 1, 32] {
            let (bytes, err) = inflate(&[3, 2, 0], &mut vec![0; size]).unwrap_err();
            assert_eq!(bytes, 0);
            assert_eq!(
                err.to_string(),
                "java.lang.RuntimeException: Invalid lookback distance found."
            );
        }
    }

    #[test]
    fn stored_and_overlapping_copies_respect_the_prefix_limit() {
        for (raw, plain) in [
            (&[1, 3, 0, 252, 255, 65, 66, 67][..], &b"ABC"[..]),
            (&[115, 4, 2, 0][..], &b"AAAA"[..]),
        ] {
            for n in 0..=plain.len() + 1 {
                let mut buf = [0xaa; 5];
                let end = n.min(plain.len());
                assert_eq!(inflate(raw, &mut buf[..n]).unwrap(), end);
                assert_eq!(&buf[..end], &plain[..end]);
                assert!(buf[end..].iter().all(|&b| b == 0xaa));
            }
        }
        let mut buf = [0; 4];
        assert_eq!(inflate(&[1, 3, 0, 252, 255, 65], &mut buf).unwrap(), 1);
        assert_eq!(buf, [65, 0, 0, 0]);
    }
}
