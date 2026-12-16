//! Additional operations supported by read-oriented plugin decoders.
#![allow(non_snake_case)]

use super::super::{interval::HtsQueryResult, HtsRecord};

pub trait ReadsQuery<R: HtsRecord> {
    type Error;
    fn queryUnmapped(&mut self) -> HtsQueryResult<'_, R, Self::Error>;
    fn queryMate(&mut self, record: &R) -> Result<Option<R>, Self::Error>;
}
