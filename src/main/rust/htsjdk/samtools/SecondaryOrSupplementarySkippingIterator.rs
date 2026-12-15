//! Cursor over alignments marked neither secondary nor supplementary.
#![allow(non_snake_case)]

use super::{util::IteratorError, SAMRecord, SecondaryAlignmentSkippingIterator};
use std::borrow::Borrow;

pub struct SecondaryOrSupplementarySkippingIterator<I: Iterator> {
    it: SecondaryAlignmentSkippingIterator<I>,
}
impl<I> SecondaryOrSupplementarySkippingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    pub fn new(source: I) -> Self {
        Self {
            it: SecondaryAlignmentSkippingIterator::withPolicy(source, true),
        }
    }
    pub fn hasCurrent(&mut self) -> bool {
        self.it.hasCurrent()
    }
    pub fn getCurrent(&mut self) -> Result<&SAMRecord, IteratorError> {
        self.it.getCurrent()
    }
    pub fn advance(&mut self) -> Result<bool, IteratorError> {
        self.it.advance()
    }
}
