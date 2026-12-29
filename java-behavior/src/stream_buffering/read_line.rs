//! Clean-room unit 09b: `java.io.BufferedReader.readLine()` on undecoded bytes.
//! Written from public documents and black-box observation of the JVM, without OpenJDK source.
//! Rules: docs/stream_buffering.md.

use super::retry;
use std::io::{self, BufRead};

/// `BufferedReader.readLine()`: appends the next line to `line`, without its end, which is `\n`, `\r` or `\r\n` (rule
/// I3); false if there is none. Every charset that extends ASCII encodes both characters as themselves.
///
/// After a `\r` the next call has to skip a `\n`: `after_cr` keeps that between the calls and is false at the start.
/// After an error `line` has the bytes that were read before it, and the next call continues behind them.
pub fn read_line<R: BufRead>(source: &mut R, after_cr: &mut bool, line: &mut Vec<u8>) -> io::Result<bool> {
    let mut found = false;
    while retry(|| source.fill_buf().map(|bytes| !bytes.is_empty()))? {
        let bytes = source.fill_buf()?;
        let start = usize::from(std::mem::take(after_cr) && bytes.starts_with(b"\n"));
        let rest = &bytes[start..];
        if let Some(n) = line_end(rest) {
            line.extend_from_slice(&rest[..n]);
            *after_cr = rest[n] == b'\r';
            source.consume(start + n + 1);
            return Ok(true);
        }
        line.extend_from_slice(rest);
        found |= !rest.is_empty();
        let used = bytes.len();
        source.consume(used);
    }
    Ok(found)
}

/// Position of the first `\n` or `\r`.
pub(super) fn line_end(bytes: &[u8]) -> Option<usize> {
    let is_end = |b: &u8| u8::from(*b == b'\n') | u8::from(*b == b'\r');
    // Without an exit inside a piece its test is compiled to vector instructions.
    let pieces = bytes.as_chunks::<32>().0;
    let clean = pieces.iter().take_while(|piece| piece.iter().fold(0, |any, b| any | is_end(b)) == 0).count();
    let start = 32 * clean;
    let (words, rest) = bytes[start..].as_chunks();
    for (i, word) in words.iter().enumerate() {
        let ends = ends(u64::from_le_bytes(*word));
        if ends != 0 {
            return Some(start + 8 * i + ends.trailing_zeros() as usize / 8);
        }
    }
    rest.iter().position(|b| is_end(b) != 0).map(|n| bytes.len() - rest.len() + n)
}

/// The lowest bit that is set lies in the first byte of the word which is `\n` or `\r`.
fn ends(word: u64) -> u64 {
    const ONES: u64 = u64::from_le_bytes([1; 8]);
    // Subtracting 1 from each byte borrows from the high bit only at a zero, and behind it.
    let zero = |x: u64| x.wrapping_sub(ONES) & !x & (ONES << 7);
    zero(word ^ (ONES * b'\n' as u64)) | zero(word ^ (ONES * b'\r' as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[u8], capacity: usize) -> Vec<String> {
        let mut source = io::BufReader::with_capacity(capacity, text);
        let (mut after_cr, mut lines, mut line) = (false, Vec::new(), Vec::new());
        while read_line(&mut source, &mut after_cr, &mut line).unwrap() {
            lines.push(String::from_utf8(std::mem::take(&mut line)).unwrap());
        }
        lines
    }

    #[test]
    fn all_line_ends_across_buffers() {
        for capacity in 1..9 {
            assert_eq!(lines(b"ab\r\n\ncd\r\re\n\rf", capacity), ["ab", "", "cd", "", "e", "", "f"]);
            assert_eq!(lines(b"\r\n", capacity), [""]);
            assert_eq!(lines(b"", capacity), [""; 0]);
        }
    }

    #[test]
    fn first_end_in_long_text() {
        for at in 0..100 {
            let mut text = vec![b'a'; 100];
            assert_eq!(line_end(&text), None);
            text[at] = b'\r';
            text[99] = b'\n';
            assert_eq!(line_end(&text), Some(at));
        }
    }
}
