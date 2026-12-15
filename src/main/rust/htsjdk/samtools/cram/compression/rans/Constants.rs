//! CRAM rANS frequency scales, state bounds and prefix sizes.
#![allow(non_upper_case_globals)]
pub struct Constants;
impl Constants {
    pub const TOTAL_FREQ_SHIFT: i32 = 12;
    pub const TOTAL_FREQ: i32 = 1 << Self::TOTAL_FREQ_SHIFT;
    pub const NUMBER_OF_SYMBOLS: i32 = 256;
    pub const RANS_4x8_LOWER_BOUND: i32 = 1 << 23;
    pub const RANS_4x8_ORDER_BYTE_LENGTH: i32 = 1;
    pub const RANS_4x8_COMPRESSED_BYTE_LENGTH: i32 = 4;
    pub const RANS_4x8_RAW_BYTE_LENGTH: i32 = 4;
    pub const RANS_4x8_PREFIX_BYTE_LENGTH: i32 = Self::RANS_4x8_ORDER_BYTE_LENGTH
        + Self::RANS_4x8_COMPRESSED_BYTE_LENGTH
        + Self::RANS_4x8_RAW_BYTE_LENGTH;
    pub const RANS_Nx16_LOWER_BOUND: i32 = 1 << 15;
}
