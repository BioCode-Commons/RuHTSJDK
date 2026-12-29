//! Random inputs for the tests that compare both forms of an equivalence.

/// The same numbers in every run (SplitMix64).
pub(crate) struct Random(u64);

impl Random {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub(crate) fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    pub(crate) fn pick<T: Copy>(&mut self, values: &[T]) -> T {
        values[self.below(values.len())]
    }
    /// Up to `most` values, often none, one or the largest number.
    pub(crate) fn many<T>(&mut self, most: usize, mut value: impl FnMut(&mut Self) -> T) -> Vec<T> {
        let n = match self.below(8) {
            0 => 0,
            1 => 1.min(most),
            2 => most,
            _ => self.below(most + 1),
        };
        (0..n).map(|_| value(self)).collect()
    }
    /// An integer, often small or next to the end of the range of a type.
    pub(crate) fn int(&mut self) -> i64 {
        const ENDS: [i64; 10] = [
            0,
            i8::MIN as i64,
            i8::MAX as i64,
            u8::MAX as i64,
            i16::MIN as i64,
            i16::MAX as i64,
            u16::MAX as i64,
            i32::MIN as i64,
            i32::MAX as i64,
            u32::MAX as i64,
        ];
        match self.below(4) {
            0 => self.pick(&ENDS) + self.pick(&[-1, 0, 1]),
            1 => self.below(200) as i64,
            2 => i64::from(self.next() as i16),
            _ => i64::from(self.next() as i32),
        }
    }
}

/// How often a test repeats its random part. `LONG_TESTS=1000` in the environment makes
/// it a thousand times as long.
pub(crate) fn rounds(usual: usize) -> usize {
    let factor = std::env::var("LONG_TESTS").ok();
    usual * factor.map_or(1, |n| n.parse().expect("LONG_TESTS is a number"))
}
