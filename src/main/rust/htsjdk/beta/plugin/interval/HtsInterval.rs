//! HTSJDK plugin coordinates are signed 64-bit values and may be open-ended.
#![allow(non_snake_case)]

pub trait HtsInterval {
    fn getQueryName(&self) -> Option<&str>;
    fn getStart(&self) -> i64;
    fn getEnd(&self) -> i64;
}

impl<T: HtsInterval + ?Sized> HtsInterval for &T {
    fn getQueryName(&self) -> Option<&str> {
        (**self).getQueryName()
    }
    fn getStart(&self) -> i64 {
        (**self).getStart()
    }
    fn getEnd(&self) -> i64 {
        (**self).getEnd()
    }
}
