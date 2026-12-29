// Clean-room unit 07, second writing: java.util.TreeMap and TreeSet.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/sorted_collections.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 07.

//! Sorted map and set on one binary tree.
//!
//! `tree` holds the shape of the tree and changes it without ever comparing (R2 to R5). `map` walks
//! down that tree with the comparator (R1, R6, R7), and `set` is a map without values.

mod map;
mod set;
mod tree;

pub use map::JavaTreeMap;
pub use set::JavaTreeSet;

/// An ordering as Java code supplies it.
pub trait JavaComparator<K> {
    /// What stands for the exception that a comparison may throw.
    type Error;
    /// `c.compare(a, b)`, or `a.compareTo(b)` for the natural order.
    fn compare(&mut self, a: &K, b: &K) -> Result<i32, Self::Error>;
}

/// What the argument of a constructor, of `putAll` or of `addAll` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A `SortedMap` or `SortedSet`, among them the key set of a `SortedMap`. `same_ordering`: the
    /// `comparator()` of the source and that of the receiving collection are both null, or the one
    /// `equals` the other (R4).
    Sorted { same_ordering: bool },
    /// Any other collection.
    Other,
}
