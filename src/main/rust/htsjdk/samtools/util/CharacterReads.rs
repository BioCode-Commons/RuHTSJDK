//! Text as `new BufferedReader(new InputStreamReader(input), size)` gets it.
//!
//! The reader of characters requests 8 KiB at a time, less the bytes that it
//! holds of an unfinished character. It goes on until the buffer is full or
//! `available()` is zero. If one of these requests fails, all that this round
//! was to give is lost, so a caller sees fewer lines than were decoded, or
//! none. An input that ends or fails has to be read this way.
//!
//! The bytes are handed on undecoded. The size counts UTF-16 units.
//!
//! Where `available()` stays zero, each request is a round of its own. Several
//! of them can be joined, if a failure waits until all before it was read: a
//! consumer that asks only when it has nothing left cannot tell.

use java_behavior::stream_buffering::{Available, BUFFER_SIZE};
use std::io::{self, BufRead, ErrorKind, Read};

pub(crate) struct CharacterReads<R> {
    input: R,
    size: usize,
    request: Box<[u8]>,
    /// Bytes behind the last complete or fitting character.
    pending: Vec<u8>,
    /// The bytes `given..filled` are still to be read.
    round: Vec<u8>,
    given: usize,
    filled: usize,
    /// Join rounds, because `available()` never grows again.
    join: bool,
    /// The end of the last complete one of the joined rounds.
    safe: usize,
    /// What the next round fails with.
    failure: Option<io::Error>,
}

impl<R: Available> CharacterReads<R> {
    pub(crate) fn new(input: R, size: usize) -> Self {
        Self {
            input,
            size,
            request: vec![0; BUFFER_SIZE].into(),
            pending: Vec::new(),
            round: vec![0; size],
            given: 0,
            filled: 0,
            join: false,
            safe: 0,
            failure: None,
        }
    }
    pub(crate) fn input(&mut self) -> &mut R {
        &mut self.input
    }
    /// The size of the next round, for a consumer that changes it.
    pub(crate) fn set_size(&mut self, size: usize) {
        self.size = size;
    }
    /// For an input whose `available()` stays zero once it was zero.
    pub(crate) fn joined(mut self) -> Self {
        self.join = true;
        self
    }

    fn append(&mut self, count: usize) {
        let end = self.filled + count;
        if end > self.round.len() {
            self.round.resize(end, 0);
        }
        self.round[self.filled..end].copy_from_slice(&self.pending[..count]);
        self.pending.drain(..count);
        self.filled = end;
    }

    /// Move complete characters to the round. Returns the UTF-16 units moved
    /// and whether the room was too small for the next character.
    fn decode(&mut self, room: usize) -> (usize, bool) {
        let bytes = &self.pending;
        if bytes.is_ascii() {
            let n = bytes.len().min(room);
            self.append(n);
            return (n, n == room);
        }
        let (mut at, mut units) = (0, 0);
        while let Some(&lead) = bytes.get(at) {
            let (length, width) = match lead {
                0xc2..=0xdf => (2, 1),
                0xe0..=0xef => (3, 1),
                0xf0..=0xf4 => (4, 2),
                _ => (1, 1),
            };
            if units + width > room {
                break;
            }
            if at + length > bytes.len() {
                self.append(at);
                return (units, false);
            }
            // A malformed sequence ends in front of the byte that breaks it.
            let tail = &bytes[at + 1..at + length];
            let valid = tail
                .iter()
                .take_while(|b| (0x80..0xc0).contains(*b))
                .count();
            at += 1 + valid;
            units += if 1 + valid == length { width } else { 1 };
        }
        let full = at < bytes.len() || units == room;
        self.append(at);
        (units, full)
    }

    fn fill(&mut self) -> io::Result<()> {
        (self.given, self.filled, self.safe) = (0, 0, 0);
        if let Some(e) = self.failure.take() {
            return Err(e);
        }
        if let Err(e) = self.requests() {
            self.filled = self.safe;
            if self.safe == 0 {
                return Err(e);
            }
            self.failure = Some(e);
        }
        Ok(())
    }

    // Equivalence: EQH-GZIP-PIECES
    fn requests(&mut self) -> io::Result<()> {
        let mut units = 0;
        loop {
            let (moved, full) = self.decode(self.size - units);
            units += moved;
            if full {
                return Ok(());
            }
            if units > 0 && self.input.available()? == 0 {
                if !self.join {
                    return Ok(());
                }
                self.safe = self.filled;
            }
            // Bytes that are characters and fit need no detour.
            let room = self.filled..self.filled + BUFFER_SIZE;
            let direct = self.pending.is_empty() && self.size - units >= BUFFER_SIZE;
            let target = match self.round.get_mut(room) {
                Some(room) if direct => room,
                // Java keeps an unfinished character in the same buffer.
                _ => &mut self.request[..BUFFER_SIZE - self.pending.len()],
            };
            let count = loop {
                match self.input.read(target) {
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    result => break result?,
                }
            };
            let bytes = &target[..count];
            if count == 0 {
                // What is left of a character is malformed.
                self.append(self.pending.len());
                return Ok(());
            }
            if direct && bytes.is_ascii() {
                self.filled += count;
                units += count;
            } else {
                self.pending.extend_from_slice(bytes);
            }
        }
    }
}

impl<R: Available> BufRead for CharacterReads<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.given == self.filled {
            self.fill()?;
        }
        Ok(&self.round[self.given..self.filled])
    }
    fn consume(&mut self, count: usize) {
        self.given = (self.given + count).min(self.filled);
    }
}
impl<R: Available> Read for CharacterReads<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = self.fill_buf()?.read(bytes)?;
        self.consume(count);
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unfinished_character_makes_the_next_request_smaller() {
        struct Traced(Vec<usize>);
        impl Read for Traced {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                let at = self.0.iter().sum::<usize>();
                for (i, byte) in bytes.iter_mut().enumerate() {
                    *byte = "\u{20ac}".as_bytes()[(at + i) % 3];
                }
                self.0.push(bytes.len());
                Ok(bytes.len())
            }
        }
        impl Available for Traced {
            fn available(&mut self) -> io::Result<usize> {
                Ok(1)
            }
        }
        let mut reads = CharacterReads::new(Traced(Vec::new()), 10_000);
        assert_eq!(reads.fill_buf().unwrap().len(), 30_000);
        assert_eq!(reads.input.0, [8192, 8190, 8190, 8190]);
    }
}
