//! Clean-room unit 09b: `java.io.BufferedWriter` over `java.io.OutputStreamWriter` in UTF-8.
//! Written from public documents and black-box observation of the JVM, without OpenJDK source.
//! Rules: docs/stream_buffering.md.
//!
//! Java buffers twice: UTF-16 units in the `BufferedWriter`, encoded bytes in the `OutputStreamWriter`. A character of
//! two units (4 bytes in UTF-8) can be cut in half where a full buffer of units is handed on.

use super::{retry, BUFFER_SIZE};
use std::fmt;
use std::io::{self, Write};

/// `new BufferedWriter(new OutputStreamWriter(out, UTF_8))`; with a `FileWriter` the same if the default charset is UTF-8.
#[derive(Debug)]
pub struct TextOutput<W> {
    chars: Chars,
    /// `chars.text[..counted]` leaves `full_at - counted` units free. The text behind it is not yet counted, but it has
    /// at most as many units as bytes, so `chars` is not full as long as the text is shorter than `full_at`.
    counted: usize,
    full_at: usize,
    encoder: Encoder<W>,
}

/// The buffer of the `BufferedWriter`: at most [`BUFFER_SIZE`] UTF-16 units.
#[derive(Debug, Default)]
struct Chars {
    /// The first unit is the second half of a character, whose first half was handed on before.
    second_half: bool,
    /// Whole characters in UTF-8.
    text: Vec<u8>,
    /// The last unit is the first half of this character.
    first_half: Option<char>,
}

impl<W: Write> TextOutput<W> {
    /// Both buffers have the default size (rules O2, O3).
    pub fn new(out: W) -> Self {
        let encoder = Encoder { out, bytes: Vec::with_capacity(BUFFER_SIZE), room: BUFFER_SIZE, first_half: None };
        TextOutput {
            chars: Chars { text: Vec::with_capacity(BUFFER_SIZE), ..Chars::default() },
            counted: 0,
            full_at: BUFFER_SIZE,
            encoder,
        }
    }

    /// `write(String)`. After an error the rest of `s` is lost, but what was buffered before is not (rule O6).
    #[inline]
    pub fn write_str(&mut self, s: &str) -> io::Result<()> {
        if self.chars.text.len() + s.len() < self.full_at {
            self.chars.text.extend_from_slice(s.as_bytes());
            return Ok(());
        }
        self.write_counted(s)
    }

    /// Rule O3: fills the buffer and hands it on as soon as it is full. Kept out of `write_str`, which has to stay small.
    #[cold]
    fn write_counted(&mut self, mut s: &str) -> io::Result<()> {
        let mut free = self.full_at - self.counted - utf16_len(&self.chars.text[self.counted..]);
        if free == 0 && !s.is_empty() {
            // Full since an error (rule O6).
            self.hand_on()?;
            free = BUFFER_SIZE;
        }
        while !s.is_empty() {
            let (head, tail) = split_at_unit(s, free);
            self.chars.text.extend_from_slice(head.as_bytes());
            free -= utf16_len(head.as_bytes());
            s = tail;
            if free == 1 {
                // The next character, if there is one, has two units.
                self.chars.first_half = s.chars().next();
            }
            let split = self.chars.first_half;
            if free == 0 || split.is_some() {
                self.set_free(0);
                self.hand_on()?;
                free = BUFFER_SIZE;
            }
            if let Some(c) = split {
                s = &s[c.len_utf8()..];
                self.chars.second_half = true;
                free -= 1;
            }
        }
        self.set_free(free);
        Ok(())
    }

    /// All of the present text is counted, and this many units are free.
    fn set_free(&mut self, free: usize) {
        self.counted = self.chars.text.len();
        self.full_at = self.counted + free;
    }

    /// Empties the buffer of units into the encoder; after an error nothing has left it.
    fn hand_on(&mut self) -> io::Result<()> {
        self.encoder.write(&mut self.chars)?;
        self.chars.second_half = false;
        self.chars.text.clear();
        self.chars.first_half = None;
        self.set_free(BUFFER_SIZE);
        Ok(())
    }

    /// `flush()`: everything reaches `out`, which is then flushed.
    pub fn flush(&mut self) -> io::Result<()> {
        self.hand_on()?;
        self.encoder.flush()
    }

    /// `close()`, except that `out` is returned open. As in Java the encoder is closed also after an error of the
    /// step before; the first error is returned.
    pub fn close(mut self) -> io::Result<W> {
        let handed_on = self.hand_on();
        let out = self.encoder.close();
        handed_on.and(out)
    }

    /// `close()` of the `OutputStreamWriter` alone: what the `BufferedWriter` holds is lost.
    pub fn close_encoder(self) -> io::Result<W> {
        self.encoder.close()
    }

    /// No `close()` at all: what is buffered is lost.
    pub fn abandon(self) -> W {
        self.encoder.out
    }
}

/// `fmt::Error` has no content: use [`TextOutput::write_str`] of the type itself where the I/O error matters.
impl<W: Write> fmt::Write for TextOutput<W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        TextOutput::write_str(self, s).map_err(|_| fmt::Error)
    }
}

/// `java.io.OutputStreamWriter`
#[derive(Debug)]
struct Encoder<W> {
    out: W,
    bytes: Vec<u8>,
    /// What `bytes` may hold: [`BUFFER_SIZE`], but after a failed write only as much as was in it (rule O6).
    room: usize,
    /// A character whose second half has not arrived.
    first_half: Option<char>,
}

impl<W: Write> Encoder<W> {
    /// Rule O2, and O7 for halves which lost the other one through an error: a lone half is replaced, and a first half
    /// is forgotten only when the character behind it was accepted too.
    fn write(&mut self, chars: &mut Chars) -> io::Result<()> {
        let mut text = &chars.text[..];
        let halves = chars.second_half || chars.first_half.is_some() || self.first_half.is_some();
        if self.bytes.len() == self.room && text.len() == BUFFER_SIZE && !halves {
            // The usual case, ASCII without a flush: the full buffer takes the place of the one just written.
            self.write_bytes()?;
            std::mem::swap(&mut self.bytes, &mut chars.text);
            return Ok(());
        }
        if chars.second_half {
            let c = self.first_half.unwrap_or('?');
            self.encode(c.encode_utf8(&mut [0; 4]).as_bytes())?;
            self.first_half = None;
        } else if self.first_half.is_some() && !text.is_empty() {
            self.encode(b"?")?;
            let next = 1 + text[1..].iter().take_while(|b| !is_first_byte(**b)).count();
            self.encode(&text[..next])?;
            self.first_half = None;
            text = &text[next..];
        }
        self.encode(text)?;
        if chars.first_half.is_some() {
            self.first_half = chars.first_half;
        }
        Ok(())
    }

    /// Rule O2: the bytes are written when the next character does not fit any more.
    fn encode(&mut self, mut text: &[u8]) -> io::Result<()> {
        loop {
            let mut n = self.room - self.bytes.len();
            if text.len() <= n {
                self.bytes.extend_from_slice(text);
                return Ok(());
            }
            while !is_first_byte(text[n]) {
                n -= 1;
            }
            self.bytes.extend_from_slice(&text[..n]);
            text = &text[n..];
            self.write_bytes()?;
        }
    }

    /// Rule O6: the bytes are gone even if the write fails, and then the next ones get no more room than these had.
    fn write_bytes(&mut self) -> io::Result<()> {
        self.room = BUFFER_SIZE;
        if self.bytes.is_empty() {
            return Ok(());
        }
        let result = self.out.write_all(&self.bytes);
        if result.is_err() {
            self.room = self.bytes.len();
        }
        self.bytes.clear();
        result
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.bytes.is_empty() {
            self.write_bytes()?;
        }
        retry(|| self.out.flush())
    }

    /// Rule O2: a half character becomes a question mark.
    fn close(mut self) -> io::Result<W> {
        if self.first_half.is_some() {
            self.encode(b"?")?;
        }
        self.flush()?;
        Ok(self.out)
    }
}

/// True for all bytes of UTF-8 text which do not continue a character.
fn is_first_byte(byte: u8) -> bool {
    byte & 0xc0 != 0x80
}

/// Length of UTF-8 text in UTF-16 units: one per character, two if it has four bytes.
pub(super) fn utf16_len(text: &[u8]) -> usize {
    if text.is_ascii() {
        return text.len();
    }
    text.iter().map(|b| usize::from(is_first_byte(*b)) + usize::from(*b >= 0xf0)).sum()
}

/// Splits behind the longest prefix which has at most `units` UTF-16 units.
pub(super) fn split_at_unit(s: &str, units: usize) -> (&str, &str) {
    let ascii = units.min(s.len());
    if s.as_bytes()[..ascii].is_ascii() {
        return s.split_at(ascii);
    }
    let mut used = 0;
    let end = s.char_indices().find(|(_, c)| {
        used += c.len_utf16();
        used > units
    });
    s.split_at(end.map_or(s.len(), |(i, _)| i))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Remembers the length of each write; a flush is 0.
    #[derive(Debug, Default)]
    struct Calls(Vec<usize>, Vec<u8>);

    impl Write for Calls {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.push(bytes.len());
            self.1.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.push(0);
            Ok(())
        }
    }

    fn output(pieces: &[&str]) -> TextOutput<Calls> {
        let mut o = TextOutput::new(Calls::default());
        pieces.iter().for_each(|s| o.write_str(s).unwrap());
        o
    }

    #[test]
    fn four_ways_to_end() {
        let text = "a".repeat(20000);
        let o = || output(&[&text[..12345], &text[12345..]]);
        assert_eq!(o().abandon().0, [8192]);
        assert_eq!(o().close_encoder().unwrap().0, [8192, 8192, 0]);
        assert_eq!(o().close().unwrap().0, [8192, 8192, 3616, 0]);
        let mut flushed = o();
        flushed.flush().unwrap();
        assert_eq!(flushed.abandon().0, [8192, 8192, 3616, 0]);
        assert_eq!(output(&[]).close().unwrap().0, [0]);
    }

    #[test]
    fn a_character_of_two_units_across_the_border() {
        let text = "a".repeat(8191);
        let o = output(&[&text, "\u{1f600}"]).close().unwrap();
        assert_eq!((&o.0[..], &o.1[8191..]), (&[8191, 4, 0][..], "\u{1f600}".as_bytes()));
        let o = output(&[&text, "\u{1f600}"]).close_encoder().unwrap();
        assert_eq!((&o.0[..], &o.1[8191..]), (&[8192, 0][..], &b"?"[..]));
    }

    #[test]
    fn a_character_is_not_split_between_two_writes() {
        let o = output(&[&"a".repeat(8191), "\u{e9}", &"b".repeat(8191)]).abandon();
        assert_eq!(o.0, [8191]);
        assert_eq!(output(&[&"\u{20ac}".repeat(9000)]).close().unwrap().0, [8190, 8190, 8190, 2430, 0]);
    }

    #[test]
    fn units() {
        assert_eq!(utf16_len("a\u{e9}\u{20ac}\u{1f600}".as_bytes()), 5);
        assert_eq!(split_at_unit("a\u{e9}\u{1f600}b", 3), ("a\u{e9}", "\u{1f600}b"));
        assert_eq!(split_at_unit("a\u{e9}\u{1f600}b", 4), ("a\u{e9}\u{1f600}", "b"));
        assert_eq!(split_at_unit("abc", 9), ("abc", ""));
    }
}
