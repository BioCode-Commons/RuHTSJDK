//! The current stream offset, in bytes or in virtual file pointers for BGZF.
#![allow(non_snake_case)]

use std::io;

pub trait LocationAware {
    /// The implementations for BGZF input panic if a damaged block has more than 64 KiB and the
    /// position is behind them.
    fn getPosition(&self) -> i64;
    /// The same with an error instead of a panic.
    fn tryPosition(&self) -> io::Result<i64> {
        Ok(self.getPosition())
    }

    // For output whose last blocks can still be in preparation. The methods are those of
    // `BlockCompressedOutputStream`. Elsewhere every position is known at once.
    #[doc(hidden)]
    fn count_marks(&mut self) {}
    #[doc(hidden)]
    fn mark(&self) -> i64 {
        self.getPosition()
    }
    #[doc(hidden)]
    fn resolve(&self, mark: i64) -> i64 {
        mark
    }
    #[doc(hidden)]
    fn settle(&mut self) -> io::Result<()> {
        Ok(())
    }
}
