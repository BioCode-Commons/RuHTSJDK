//! Decisions made by the BAM coordinate query iterators.
#![allow(non_snake_case, non_camel_case_types)]

use super::{BAMRecord, BAMRecordError, SAMRecord, SAMRecordError};
use std::fmt;

macro_rules! decisions {
    ($name:ident, $($case:ident),+ ) => {
        #[derive(Debug,Clone,Copy,Eq,PartialEq,Ord,PartialOrd,Hash)]
        pub enum $name { $($case),+ }
        impl $name {
            pub const fn values()-> &'static [Self] { &[$(Self::$case),+] }
            pub const fn ordinal(self)->i32 { self as i32 }
            pub const fn name(self)->&'static str {
                match self { $(Self::$case=>stringify!($case)),+ }
            }
            pub fn valueOf(name:&str)->Result<Self,String> {
                Self::values().iter().copied().find(|v|v.name()==name).ok_or_else(||
                    format!("No enum constant htsjdk.samtools.BAMIteratorFilter.{}.{name}",stringify!($name)))
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {f.write_str(self.name())}
        }
    }
}

decisions!(IntervalComparison, BEFORE, AFTER, OVERLAPPING, CONTAINED);
decisions!(
    FilteringIteratorState,
    MATCHES_FILTER,
    STOP_ITERATION,
    CONTINUE_ITERATION
);

pub trait BAMIteratorFilter {
    fn compareToFilter(
        &mut self,
        record: &SAMRecord,
    ) -> Result<FilteringIteratorState, SAMRecordError>;

    /// Native filters can inspect the fixed BAM fields and decode just the CIGAR
    /// when needed. Custom SAM filters default to a materialized view.
    fn compareToBAMFilter(
        &mut self,
        record: &mut BAMRecord,
    ) -> Result<FilteringIteratorState, BAMRecordError> {
        Ok(self.compareToFilter(record.asSAMRecord()?)?)
    }
}
