// Clean-room unit 02: iteration order of java.util.HashMap and HashSet.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/hash_map.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 02.

//! `JavaHashMap` and `JavaHashSet` iterate in the order in which `java.util.HashMap` and `java.util.HashSet` of Java 17
//! (Temurin 17.0.21.1) do after the same calls.
//!
//! The rules are numbered in MODEL.md, the experiments behind them are P01 to P16 in `probe/` and `evidence/`.
//!
//! | Java | here |
//! |---|---|
//! | `new HashMap<>(map)`, `putAll(map)` | [`JavaHashMap::from_entries`], [`JavaHashMap::put_all`]; the length of the iterator is `map.size()` |
//! | `map.clone()` | [`Clone::clone`]: as in Java the copy may iterate in another order than the original |
//! | `new HashSet<>(collection)`, `addAll` | [`JavaHashSet::from_elements`], [`JavaHashSet::add_all`] |
//! | `computeIfAbsent`, `compute`, `merge`, `computeIfPresent` | methods of the same names; `Option` stands for "or null" |
//! | `Iterator.remove`, `removeIf`, `retainAll`, on the map's three views as well, `values().remove(v)` | `retain` |
//! | `keySet().remove(k)`, `entrySet().remove(e)`, `remove(k, v)` | `remove`, `remove_if` |
//! | `removeAll(c)` on the set or on `keySet()` | `remove_all` |
//! | `Collectors.groupingBy(f)` | `compute_if_absent` for every element |
//! | `Collectors.toMap(k, v)` | `put_if_absent` for every element |
//! | `Collectors.toMap(k, v, merge)` | `merge` for every element |
//! | `Collectors.toSet()` | `add` for every element |
//! | `Collectors.partitioningBy(p)` | not a `HashMap`: always `false`, then `true` |

mod key;
mod map;
mod set;
mod tree;

pub use key::{string_hash_code, JavaKey, JavaString};
pub use map::{capacity_of_copy, IllegalArgument, IntoIter, Iter, IterMut, JavaHashMap};
pub use set::JavaHashSet;
