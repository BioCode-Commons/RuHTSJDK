//! The current stream offset, in bytes or in virtual file pointers for BGZF.
#![allow(non_snake_case)]

pub trait LocationAware {
    fn getPosition(&self) -> i64;
}
