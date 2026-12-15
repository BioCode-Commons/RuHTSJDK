//! CRAM rANS 4x8 has only an encoding order.
#![allow(non_snake_case)]
use super::{RANSNx16Params, RANSOrder, RANSParams};

#[derive(Clone, Copy, Debug)]
pub struct RANS4x8Params {
    order: RANSOrder,
}
impl RANS4x8Params {
    pub const fn new(order: RANSOrder) -> Self {
        Self { order }
    }
    pub const fn getOrder(&self) -> RANSOrder {
        self.order
    }
    pub const fn getFormatFlags(&self) -> i32 {
        match self.order {
            RANSOrder::ZERO => 0,
            RANSOrder::ONE => RANSNx16Params::ORDER_FLAG_MASK,
        }
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl RANSParams for RANS4x8Params {
    fn getFormatFlags(&self) -> i32 {
        self.getFormatFlags()
    }
    fn getOrder(&self) -> RANSOrder {
        self.getOrder()
    }
}
impl std::fmt::Display for RANS4x8Params {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RANS4x8Params{{order={}}}", self.order)
    }
}
