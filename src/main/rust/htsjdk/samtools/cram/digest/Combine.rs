//! Combines an accumulated CRAM content digest with one new record digest.
use std::io;

pub trait Combine<T> {
    fn combine(&self, state: T, update: T) -> io::Result<T>;

    /// Replace the accumulator after a successful calculation. Combiners
    /// that mutate a Java array override this to retain the original storage.
    fn update(&self, state: &mut T, update: T) -> io::Result<()>
    where
        T: Clone,
    {
        *state = self.combine(state.clone(), update)?;
        Ok(())
    }
}

/// A Rust closure can supply a custom operation in place of a Java lambda.
impl<T, F: Fn(T, T) -> io::Result<T>> Combine<T> for F {
    fn combine(&self, state: T, update: T) -> io::Result<T> {
        self(state, update)
    }
}
