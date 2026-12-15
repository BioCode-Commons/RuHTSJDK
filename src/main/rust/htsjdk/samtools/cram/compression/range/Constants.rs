//! Adaptive arithmetic coder limits.
pub struct Constants;
impl Constants {
    pub const NUMBER_OF_SYMBOLS: i32 = 256;
    pub const MAX_FREQ: i32 = (1 << 16) - 17;
    pub const STEP: i32 = 16;
    pub const MAX_RANGE: i64 = 0xffff_ffff;
}
