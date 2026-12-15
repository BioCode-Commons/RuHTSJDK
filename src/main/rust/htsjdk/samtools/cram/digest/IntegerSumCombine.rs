//! Java integer addition preserves the low 32 bits on overflow.
use super::Combine;
use std::io;

#[derive(Clone, Copy, Debug, Default)]
pub struct IntegerSumCombine;
impl IntegerSumCombine {
    pub const fn new() -> Self {
        Self
    }
}
impl Combine<i32> for IntegerSumCombine {
    fn combine(&self, state: i32, update: i32) -> io::Result<i32> {
        Ok(state.wrapping_add(update))
    }
}
