//! Clean-room unit 09b: `java.nio.file.Files.lines(path)` in UTF-8.
//! Written from public documents and black-box observation of the JVM, without OpenJDK source.
//! Rules: docs/stream_buffering.md.

use super::read_line::line_end;
use super::text_output::{split_at_unit, utf16_len};
use super::{retry, Available, BUFFER_SIZE};
use std::fmt;
use std::io;

/// Why `Files.lines` stopped before the end.
#[derive(Debug)]
pub enum LinesError {
    /// The exception of the source.
    Io(io::Error),
    /// `java.nio.charset.MalformedInputException`; `length` is its `getInputLength()`.
    Malformed { length: usize },
}

impl fmt::Display for LinesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LinesError::Io(error) => error.fmt(f),
            LinesError::Malformed { length } => {
                write!(f, "java.nio.charset.MalformedInputException: Input length = {length}")
            }
        }
    }
}

impl std::error::Error for LinesError {}

/// `Files.lines(path)`, read to its end, for a path whose file system provider hands out `source`; the same as
/// `Files.newBufferedReader(path).lines()`. Calls `line` for every line before the first failure (rules L1 to L5).
///
/// For a path of the default file system the lines are those of a source that never has anything available: pass
/// [`NoneAvailable`](super::NoneAvailable) (rule L6).
pub fn read_lines<R: Available>(source: &mut R, mut line: impl FnMut(&str)) -> Result<(), LinesError> {
    let mut chars = Chars { source, bytes: Vec::with_capacity(BUFFER_SIZE), text: String::new() };
    // The part of a line that was found so far; `begun` tells an empty one from none.
    let (mut part, mut begun) = (String::new(), false);
    let mut after_cr = false;
    loop {
        if !chars.fill()? {
            if !begun {
                return Ok(());
            }
            // Rule L1: the last line has no end. Java looks for another one and asks the source again.
            line(&part);
            part.clear();
            begun = false;
        }
        let mut text = &chars.text[..];
        if std::mem::take(&mut after_cr) {
            text = text.strip_prefix('\n').unwrap_or(text);
        }
        while let Some(n) = line_end(text.as_bytes()) {
            if begun {
                part.push_str(&text[..n]);
                line(&part);
                part.clear();
                begun = false;
            } else {
                line(&text[..n]);
            }
            let cr = text[n..].starts_with('\r');
            text = &text[n + 1..];
            if cr {
                after_cr = text.is_empty();
                text = text.strip_prefix('\n').unwrap_or(text);
            }
        }
        if !text.is_empty() {
            part.push_str(text);
            begun = true;
        }
    }
}

/// The `BufferedReader` and, below it, the `InputStreamReader` with a decoder that reports malformed input.
struct Chars<'a, R> {
    source: &'a mut R,
    /// Not yet decoded, at most [`BUFFER_SIZE`].
    bytes: Vec<u8>,
    /// The characters of the last `fill`, at most [`BUFFER_SIZE`] UTF-16 units.
    text: String,
}

impl<R: Available> Chars<'_, R> {
    /// Rule L1: decodes until `text` is full or, if it is not empty, the source has nothing available. False at the end.
    /// Rule L2: what was decoded in a call that fails is lost.
    fn fill(&mut self) -> Result<bool, LinesError> {
        self.text.clear();
        let mut free = BUFFER_SIZE;
        loop {
            let (valid, malformed) = decodable(&self.bytes);
            let (head, tail) = split_at_unit(valid, free);
            self.text.push_str(head);
            free -= utf16_len(head.as_bytes());
            // Rule L5: with too little room Java returns what it has; the next call fails.
            let failure = malformed.filter(|m| tail.is_empty() && free >= m.room);
            let full = free == 0 || !tail.is_empty() || malformed.is_some();
            let used = head.len();
            self.bytes.drain(..used);
            if let Some(Malformed { length, .. }) = failure {
                return Err(LinesError::Malformed { length });
            }
            if full {
                return Ok(true);
            }
            // Rule L3: an exception of `available()` means that nothing is available.
            if !self.text.is_empty() && retry(|| self.source.available()).unwrap_or(0) == 0 {
                return Ok(true);
            }
            let held = self.bytes.len();
            self.bytes.resize(BUFFER_SIZE, 0);
            let got = retry(|| self.source.read(&mut self.bytes[held..]));
            self.bytes.truncate(held + *got.as_ref().unwrap_or(&0));
            if got.map_err(LinesError::Io)? == 0 {
                return if held == 0 { Ok(!self.text.is_empty()) } else { Err(LinesError::Malformed { length: held }) };
            }
        }
    }
}

/// Input that is no UTF-8.
#[derive(Clone, Copy)]
struct Malformed {
    length: usize,
    /// Rule L5: the UTF-16 units that must be free in the output for the decoder to notice it.
    room: usize,
}

/// The longest prefix of complete characters and, unless only an incomplete one follows, the malformed input behind it.
/// Rule L4: its length is that of the Unicode standard (table 3-7), except that an encoded surrogate is one sequence:
/// `ed a0` is incomplete, `ed a0 80` malformed as a whole.
fn decodable(bytes: &[u8]) -> (&str, Option<Malformed>) {
    let error = match std::str::from_utf8(bytes) {
        Ok(text) => return (text, None),
        Err(error) => error,
    };
    let (valid, rest) = bytes.split_at(error.valid_up_to());
    let length = match rest {
        [0xed, 0xa0..=0xbf] => None,
        [0xed, 0xa0..=0xbf, 0x80..=0xbf, ..] => Some(3),
        [0xed, 0xa0..=0xbf, ..] => Some(2),
        _ => error.error_len(),
    };
    let malformed = length.map(|length| {
        let room = match (rest[0], length) {
            (0xc2..=0xdf, _) | (0xe0..=0xef, 2..) => 1,
            (0xf0..=0xf4, 3) => 2,
            _ => 0,
        };
        Malformed { length, room }
    });
    (std::str::from_utf8(valid).unwrap_or_default(), malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(mut bytes: &[u8]) -> (Vec<String>, Option<usize>) {
        let mut lines = Vec::new();
        let result = read_lines(&mut bytes, |line| lines.push(line.to_string()));
        let length = result.err().map(|error| match error {
            LinesError::Malformed { length } => length,
            LinesError::Io(error) => panic!("{error}"),
        });
        (lines, length)
    }

    #[test]
    fn line_ends() {
        let (found, error) = lines("a\r\nb\rc\n\n\u{e9}".as_bytes());
        assert_eq!((found, error), (["a", "b", "c", "", "\u{e9}"].map(String::from).to_vec(), None));
        assert_eq!(lines(b""), (vec![], None));
        let long = "x".repeat(20000);
        assert_eq!(lines(long.as_bytes()), (vec![long], None));
    }

    #[test]
    fn malformed_input_hides_the_lines_decoded_with_it() {
        assert_eq!(lines(b"a\nb\xff\n"), (vec![], Some(1)));
        // The end of the data is only seen by the next request.
        assert_eq!(lines(b"a\nb\xe4\xb8"), (vec!["a".to_string()], Some(2)));
        assert_eq!(lines(b"\xed\xa0\x80\n").1, Some(3));
        assert_eq!(lines(b"\xed\xa0\n").1, Some(2));
        assert_eq!(lines(b"\xed\xa0").1, Some(2));
        assert_eq!(lines(b"\xf0\x9f\x98\n").1, Some(3));
    }

    #[test]
    fn malformed_input_behind_a_full_buffer() {
        // 8192 bytes, then 4095 units which fill the output.
        let text = format!("a\n{}{}\n", "\u{e9}".repeat(4095), "x".repeat(4094));
        let after = |bad: &[u8]| lines(&[text.as_bytes(), bad].concat()).0.len();
        assert_eq!((after(b"\xff"), after(b"\xe4A")), (0, 0));
        assert_eq!((after(b"\xc3A"), after(b"\xe4\xb8A"), after(b"\xed\xa0\x80")), (2, 2, 2));
    }
}
