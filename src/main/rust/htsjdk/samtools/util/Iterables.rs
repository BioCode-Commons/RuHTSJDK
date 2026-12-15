//! Collect elements from HTSJDK iterators and iterables in encounter order.

pub enum Iterables {}

impl Iterables {
    /// Java `slurp(Iterator)` and `slurp(Iterable)` share the same native
    /// implementation. Pass a mutable iterator reference to consume it in place.
    pub fn slurp<I: IntoIterator>(source: I) -> Vec<I::Item> {
        source.into_iter().collect()
    }
}
