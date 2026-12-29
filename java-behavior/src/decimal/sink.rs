// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

//! Where the texts go: a `String` or a `Vec<u8>`.

/// Room that a short text is written into.
pub(crate) const ROOM: usize = 48;

mod sealed {
    pub trait Sealed {}
    impl Sealed for String {}
    impl Sealed for Vec<u8> {}
}

/// `String` or `Vec<u8>`. Bytes are the faster choice: they are written in place, a `String` checks them first.
pub trait TextSink: sealed::Sealed {
    #[doc(hidden)]
    fn push_text(&mut self, text: &str);
    /// Appends the first bytes of a buffer that `write` fills with ASCII; it returns their number.
    #[doc(hidden)]
    fn push_with(&mut self, write: impl FnOnce(&mut [u8; ROOM]) -> usize);
}

impl TextSink for String {
    #[inline]
    fn push_text(&mut self, text: &str) {
        self.push_str(text);
    }

    #[inline(always)]
    fn push_with(&mut self, write: impl FnOnce(&mut [u8; ROOM]) -> usize) {
        let mut buf = [b' '; ROOM];
        let len = write(&mut buf);
        if let Ok(s) = std::str::from_utf8(&buf) {
            let end = self.len() + len;
            self.push_str(s); // a copy of fixed length is faster than one of `len` bytes
            self.truncate(end);
        }
    }
}

impl TextSink for Vec<u8> {
    #[inline]
    fn push_text(&mut self, text: &str) {
        self.extend_from_slice(text.as_bytes());
    }

    #[inline(always)]
    fn push_with(&mut self, write: impl FnOnce(&mut [u8; ROOM]) -> usize) {
        let start = self.len();
        self.extend_from_slice(&[0; ROOM]);
        if let Some(buf) = self.last_chunk_mut() {
            let len = write(buf);
            self.truncate(start + len);
        }
    }
}
