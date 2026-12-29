// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

//! Digit output.

use super::sink::{TextSink, ROOM};

static PAIRS: [u8; 200] = {
    let mut t = [0u8; 200];
    let mut i = 0;
    while i < 100 {
        t[2 * i] = b'0' + (i / 10) as u8;
        t[2 * i + 1] = b'0' + (i % 10) as u8;
        i += 1;
    }
    t
};

/// Writes `n` right-aligned into `out`; the bytes to its left keep their content.
#[inline]
pub(crate) fn write_u64(mut n: u64, out: &mut [u8]) {
    let mut p = out.len();
    while n >= 100 && p >= 2 {
        let r = (n % 100) as usize * 2;
        n /= 100;
        p -= 2;
        out[p] = PAIRS[r];
        out[p + 1] = PAIRS[r + 1];
    }
    if n >= 10 && p >= 2 {
        let r = n as usize * 2;
        out[p - 2] = PAIRS[r];
        out[p - 1] = PAIRS[r + 1];
    } else if p >= 1 {
        out[p - 1] = b'0' + n as u8;
    }
}

/// The eight decimal digits of `n < 10^8` as ASCII, the first digit in the lowest byte. The digits are split in
/// halves three times, all parts at once; the divisions are multiplications checked by the test `eight_digits`.
#[inline]
pub(crate) fn ascii8(n: u32) -> u64 {
    let n = n as u64;
    let high = n / 10_000;
    let fours = high | (n - high * 10_000) << 32;
    let hundreds = ((fours * 10_486) >> 20) & 0x0000_007f_0000_007f;
    let pairs = hundreds | (fours - hundreds * 100) << 16;
    let tens = ((pairs * 103) >> 10) & 0x000f_000f_000f_000f;
    (tens | (pairs - tens * 10) << 8) | 0x3030_3030_3030_3030
}

/// Number of zeros at the end of the 16 digits `a`, `b` made by [`ascii8`].
#[inline]
pub(crate) fn trailing_zero_digits(a: u64, b: u64) -> usize {
    let both = (a as u128 | (b as u128) << 64) ^ 0x3030_3030_3030_3030_3030_3030_3030_3030;
    (both.leading_zeros() / 8) as usize
}

pub(crate) fn push_repeated(byte: u8, mut n: usize, out: &mut impl TextSink) {
    while n > 0 {
        let k = n.min(ROOM);
        out.push_with(|buf| {
            buf.fill(byte);
            k
        });
        n -= k;
    }
}

/// A number in decimal notation: `0.digits * 10^point`, shown with `whole` digits before and `fraction` digits
/// behind the decimal point. The caller has rounded: no digit lies behind the last place shown.
#[derive(Clone, Copy)]
pub(crate) struct Fixed<'a> {
    pub digits: &'a [u8],
    pub point: i32,
    pub whole: usize,
    pub fraction: usize,
    /// Digits per group, 0 for none.
    pub group: usize,
    /// Show the point also without a fraction.
    pub always_point: bool,
}

impl Fixed<'_> {
    pub fn len(&self) -> usize {
        let separators = if self.group > 0 && self.whole > 0 { (self.whole - 1) / self.group } else { 0 };
        self.whole + separators + self.behind()
    }

    /// Characters from the point on.
    #[inline]
    fn behind(&self) -> usize {
        if self.fraction > 0 || self.always_point {
            1 + self.fraction
        } else {
            0
        }
    }

    pub fn push(&self, out: &mut impl TextSink) {
        let len = self.len();
        if len <= ROOM {
            return out.push_with(|buf| {
                buf.fill(b'0');
                self.fill(&mut buf[..len]);
                len
            });
        }
        // Long texts: digit after digit, a buffer at a time.
        let lead = self.whole as i32 - self.point; // position of the first digit in the unseparated text
        let digit =
            |i: usize| usize::try_from(i as i32 - lead).ok().and_then(|i| self.digits.get(i)).copied().unwrap_or(b'0');
        let (mut i, mut comma, mut point) = (0, false, self.behind() > 0);
        while i < self.whole + self.fraction || point {
            out.push_with(|buf| {
                for (n, b) in buf.iter_mut().enumerate() {
                    if i == self.whole && point {
                        *b = b'.';
                        point = false;
                    } else if comma {
                        *b = b',';
                        comma = false;
                    } else if i < self.whole + self.fraction {
                        *b = digit(i);
                        i += 1;
                        comma = self.group > 0 && i < self.whole && (self.whole - i).is_multiple_of(self.group);
                    } else {
                        return n;
                    }
                }
                ROOM
            });
        }
    }

    /// `buf` has the length of the text and holds zeros.
    #[inline]
    fn fill(&self, buf: &mut [u8]) {
        let lead = self.whole as i32 - self.point;
        let before = (self.point.max(0) as usize).min(self.digits.len()); // digits before the point
        let point_at = buf.len() - self.behind();
        if before > 0 {
            let lead = lead as usize;
            if self.group == 0 || self.whole <= self.group {
                buf[lead..lead + before].copy_from_slice(&self.digits[..before]);
            } else {
                for (i, d) in self.digits[..before].iter().enumerate() {
                    let right = self.whole - lead - i; // digits from here to the point
                    buf[point_at - right - (right - 1) / self.group] = *d;
                }
            }
        }
        if self.group > 0 {
            let mut p = self.group;
            while p < self.whole {
                buf[point_at - p - p / self.group] = b',';
                p += self.group;
            }
        }
        if self.behind() > 0 {
            buf[point_at] = b'.';
            let rest = &self.digits[before..];
            if !rest.is_empty() {
                let start = point_at + 1 + (-self.point).max(0) as usize;
                buf[start..start + rest.len()].copy_from_slice(rest);
            }
        }
    }
}
