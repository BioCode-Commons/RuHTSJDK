// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

//! Unsigned integers of any size, as small as the crate needs them.

use std::cmp::Ordering;

/// Little-endian base 2^32, without leading zero words; zero is empty.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Big(Vec<u32>);

const BILLION: u32 = 1_000_000_000;

impl Big {
    pub fn from_u64(n: u64) -> Big {
        let mut b = Big(vec![n as u32, (n >> 32) as u32]);
        b.trim();
        b
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    pub fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    pub fn is_odd(&self) -> bool {
        self.0.first().is_some_and(|w| w & 1 == 1)
    }

    pub fn mul_add(&mut self, factor: u32, add: u32) {
        let mut carry = add as u64;
        for w in &mut self.0 {
            carry += *w as u64 * factor as u64;
            *w = carry as u32;
            carry >>= 32;
        }
        if carry != 0 {
            self.0.push(carry as u32);
        }
        self.trim();
    }

    pub fn mul_pow5(&mut self, mut n: u32) {
        while n >= 13 {
            self.mul_add(1_220_703_125, 0);
            n -= 13;
        }
        self.mul_add(5u32.pow(n), 0);
    }

    pub fn mul_pow10(&mut self, mut n: u32) {
        while n >= 9 {
            self.mul_add(BILLION, 0);
            n -= 9;
        }
        self.mul_add(10u32.pow(n), 0);
    }

    pub fn shl(&mut self, n: u32) {
        if self.is_zero() {
            return;
        }
        self.mul_add(1 << (n % 32), 0);
        self.0.splice(0..0, std::iter::repeat_n(0, (n / 32) as usize));
    }

    /// `self * 2^max(two, 0) * 10^max(-ten, 0)`: one side of a comparison without fractions.
    pub fn shl_exp(mut self, two: i32, ten: i32) -> Big {
        self.shl(two.max(0) as u32);
        self.mul_pow10((-ten).max(0) as u32);
        self
    }

    /// Divides in place, returns the remainder.
    pub fn div_small(&mut self, d: u32) -> u32 {
        let mut r = 0u64;
        for w in self.0.iter_mut().rev() {
            let n = r << 32 | *w as u64;
            *w = (n / d as u64) as u32;
            r = n % d as u64;
        }
        self.trim();
        r as u32
    }

    pub fn add(&self, other: &Big) -> Big {
        let (a, b) = if self.0.len() >= other.0.len() { (&self.0, &other.0) } else { (&other.0, &self.0) };
        let mut sum = Vec::with_capacity(a.len() + 1);
        let mut carry = 0u64;
        for (i, w) in a.iter().enumerate() {
            carry += *w as u64 + b.get(i).copied().unwrap_or(0) as u64;
            sum.push(carry as u32);
            carry >>= 32;
        }
        sum.push(carry as u32);
        let mut s = Big(sum);
        s.trim();
        s
    }

    /// `self - other` for `self >= other`.
    pub fn sub(&self, other: &Big) -> Big {
        let mut difference = Vec::with_capacity(self.0.len());
        let mut borrow = 0i64;
        for (i, w) in self.0.iter().enumerate() {
            borrow += *w as i64 - other.0.get(i).copied().unwrap_or(0) as i64;
            difference.push(borrow as u32);
            borrow >>= 32;
        }
        let mut d = Big(difference);
        d.trim();
        d
    }

    /// Decimal digits; "0" for zero.
    pub fn to_decimal(&self) -> String {
        let mut rest = self.clone();
        let mut groups = Vec::with_capacity(self.0.len() + self.0.len() / 8 + 1);
        while !rest.is_zero() {
            groups.push(rest.div_small(BILLION));
        }
        let mut s = groups.pop().unwrap_or(0).to_string();
        for g in groups.iter().rev() {
            s.push_str(&format!("{g:09}"));
        }
        s
    }
}

impl PartialOrd for Big {
    fn partial_cmp(&self, other: &Big) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Big {
    fn cmp(&self, other: &Big) -> Ordering {
        self.0.len().cmp(&other.0.len()).then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }
}
