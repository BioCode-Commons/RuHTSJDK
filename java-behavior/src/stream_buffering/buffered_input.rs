//! Clean-room unit 09b: `java.io.BufferedInputStream`.
//! Written from public documents and black-box observation of the JVM, without OpenJDK source.
//! Rules: docs/stream_buffering.md.

use super::{retry, Available, JavaError};
use std::io::{self, Read};

/// `java.io.BufferedInputStream`.
#[derive(Debug)]
pub struct BufferedInput<R> {
    source: R,
    /// Size of a new object; a mark lets the buffer grow beyond it.
    size: usize,
    buffer: Vec<u8>,
    /// `buffer[next..end]` is held back; what precedes `next` serves the mark and [`BufferedInput::change_position`].
    next: usize,
    end: usize,
    mark: Option<Mark>,
}

#[derive(Clone, Copy, Debug)]
struct Mark {
    at: usize,
    limit: usize,
}

impl<R> BufferedInput<R> {
    /// `new BufferedInputStream(source, size)`; an `IllegalArgumentException` if `size` is 0.
    pub fn new(source: R, size: usize) -> io::Result<Self> {
        if size == 0 {
            return Err(JavaError::new("java.lang.IllegalArgumentException", "Buffer size <= 0").into());
        }
        Ok(BufferedInput { source, size, buffer: vec![0; size], next: 0, end: 0, mark: None })
    }

    /// `mark(limit)`.
    pub fn mark(&mut self, limit: usize) {
        self.mark = Some(Mark { at: self.next, limit });
    }

    /// `reset()`: back to the mark, an `IOException` if there is none or if it was given up.
    pub fn reset(&mut self) -> io::Result<()> {
        match self.mark {
            Some(mark) => {
                self.next = mark.at;
                Ok(())
            }
            None => Err(JavaError::new("java.io.IOException", "Resetting to invalid mark").into()),
        }
    }

    /// The bytes held back (from `pos` to `count` in the Java class).
    pub fn buffered(&self) -> &[u8] {
        &self.buffer[self.next..self.end]
    }

    /// Forgets the held bytes and the mark, as if a new object were put over the same source.
    pub fn discard(&mut self) {
        self.buffer.truncate(self.size);
        self.next = 0;
        self.end = 0;
        self.mark = None;
    }

    /// Moves within the buffer, also back over delivered bytes: `pos += delta` if `0 <= pos + delta < count`, with the
    /// protected fields of the Java class, as `SeekableBufferedStream` of HTSJDK does it. Otherwise false, and nothing
    /// changes. Rule I8: reads and skips that go past the buffer leave both fields as they are.
    pub fn change_position(&mut self, delta: i64) -> bool {
        match (self.next as i64).checked_add(delta) {
            Some(next) if next >= 0 && next < self.end as i64 => {
                self.next = next as usize;
                true
            }
            _ => false,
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

    /// The source, without the bytes held back.
    pub fn into_inner(self) -> R {
        self.source
    }
}

impl<R: Read> BufferedInput<R> {
    /// `read()`: `None` at the end.
    #[inline]
    pub fn read_byte(&mut self) -> io::Result<Option<u8>> {
        if self.next == self.end {
            self.fill()?;
            if self.next == self.end {
                return Ok(None);
            }
        }
        self.next += 1;
        Ok(Some(self.buffer[self.next - 1]))
    }

    /// Asks the source once for more, when all held bytes are delivered.
    /// Rule I1: without a mark the whole buffer is free. Rule I7: with a mark the bytes behind it stay and only the
    /// rest of the buffer is asked for. If there is no rest, the bytes before the mark make room; if there are none,
    /// the buffer doubles, but not beyond the limit; if it has that size already, the mark is given up.
    #[cold]
    fn fill(&mut self) -> io::Result<()> {
        match &mut self.mark {
            Some(mark) if self.end < self.buffer.len() || mark.at > 0 => {
                if self.end == self.buffer.len() {
                    self.buffer.copy_within(mark.at.., 0);
                    self.end -= mark.at;
                    self.next = self.end;
                    mark.at = 0;
                }
            }
            Some(mark) if self.buffer.len() < mark.limit => {
                let size = self.buffer.len().saturating_mul(2).min(mark.limit);
                self.buffer.resize(size, 0);
            }
            _ => {
                self.mark = None;
                self.next = 0;
                self.end = 0;
            }
        }
        self.end += retry(|| self.source.read(&mut self.buffer[self.end..]))?;
        Ok(())
    }

    /// Delivers held bytes, after one call of the source if there are none; 0 at the end.
    fn read_some(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.next == self.end {
            if self.mark.is_none() && out.len() >= self.buffer.len() {
                return retry(|| self.source.read(out));
            }
            self.fill()?;
        }
        let n = out.len().min(self.end - self.next);
        out[..n].copy_from_slice(&self.buffer[self.next..self.next + n]);
        self.next += n;
        Ok(n)
    }
}

impl<R: Available> Read for BufferedInput<R> {
    /// `read(out, 0, out.length)`, rule I1: goes on after a part as long as the source has bytes available.
    #[inline]
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = out.len();
        if n <= self.end - self.next {
            out.copy_from_slice(&self.buffer[self.next..self.next + n]);
            self.next += n;
            return Ok(n);
        }
        let mut done = 0;
        loop {
            let got = self.read_some(&mut out[done..])?;
            done += got;
            if got == 0 || done == n || retry(|| self.source.available())? == 0 {
                return Ok(done);
            }
        }
    }
}

impl<R: Available> Available for BufferedInput<R> {
    /// `available()`: the held bytes and what the source answers.
    fn available(&mut self) -> io::Result<usize> {
        let below = retry(|| self.source.available())?;
        Ok(below.saturating_add(self.end - self.next).min(i32::MAX as usize))
    }

    /// `skip(n)`, rule I4: held bytes only, if there are any; otherwise the source skips, or, with a mark,
    /// the buffer is filled first.
    fn skip(&mut self, n: u64) -> io::Result<u64> {
        if n == 0 {
            return Ok(0);
        }
        if self.next == self.end {
            if self.mark.is_none() {
                return retry(|| self.source.skip(n));
            }
            self.fill()?;
        }
        let skipped = n.min((self.end - self.next) as u64);
        self.next += skipped as usize;
        Ok(skipped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(size: usize) -> BufferedInput<&'static [u8]> {
        BufferedInput::new(&b"0123456789abcdefghij"[..], size).unwrap()
    }

    #[test]
    fn long_reads_pass_the_buffer_only_without_a_mark() {
        let mut out = [0; 6];
        let mut a = input(4);
        assert_eq!(a.read(&mut out).unwrap(), 6);
        assert_eq!((a.buffered(), a.get_ref().len()), (&b""[..], 14));
        let mut a = input(4);
        a.mark(8);
        assert_eq!(a.read(&mut out).unwrap(), 6);
        assert_eq!((a.buffered(), a.get_ref().len()), (&b"67"[..], 12));
        a.reset().unwrap();
        assert_eq!(a.read_byte().unwrap(), Some(b'0'));
    }

    #[test]
    fn mark_is_given_up_when_the_limit_is_passed() {
        let mut a = input(4);
        a.mark(5);
        assert_eq!(a.read(&mut [0; 5]).unwrap(), 5);
        a.reset().unwrap();
        assert_eq!(a.read(&mut [0; 6]).unwrap(), 6);
        let error = a.reset().unwrap_err();
        assert_eq!(error.to_string(), "java.io.IOException: Resetting to invalid mark");
    }

    #[test]
    fn skip_takes_what_is_held() {
        let mut a = input(4);
        a.read_byte().unwrap();
        assert_eq!(a.skip(9).unwrap(), 3);
        assert_eq!(a.skip(9).unwrap(), 9);
        assert_eq!(a.available().unwrap(), 7);
        assert_eq!(a.skip(9).unwrap(), 7);
        assert_eq!(a.read_byte().unwrap(), None);
    }

    #[test]
    fn position_moves_inside_the_buffer() {
        let mut a = input(4);
        assert!(!a.change_position(0));
        a.read_exact(&mut [0; 3]).unwrap();
        assert!(!a.change_position(1) && !a.change_position(-4) && !a.change_position(i64::MAX));
        assert!(a.change_position(-3));
        assert_eq!(a.buffered(), b"0123");
        a.discard();
        assert_eq!(a.read_byte().unwrap(), Some(b'4'));
    }

    #[test]
    fn size_zero() {
        let error = BufferedInput::new(&b""[..], 0).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(error.to_string(), "java.lang.IllegalArgumentException: Buffer size <= 0");
    }
}
