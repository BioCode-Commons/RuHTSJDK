/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */
//! The order in which Java iterates over the attributes of a variant.
//!
//! In HTSJDK the names pass through one `HashMap` after another: the codec puts them into
//! the first in file order, each builder copies that map into its own, and edits change the
//! copy. `VariantAttributes` keeps file order, so this type records what happened to the
//! maps and applies the same calls to the model of `HashMap` when something asks for the
//! order. Most records are written without such a question.

use super::VariantAttributes;
use crate::htsjdk::samtools::util::fast_hash::{FastHashMap, FastHasher};
use java_behavior::hash_map::JavaHashMap;
use std::{
    cell::RefCell,
    hash::{Hash, Hasher},
    sync::{Arc, OnceLock},
};

type Map<'a> = JavaHashMap<&'a str, ()>;

/// How the first map received its names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Source {
    /// `new HashMap<>(n)`, or `new HashMap<>()`, and one `put` for each name.
    Puts(Option<i32>),
    /// The same, and then `putAll` into a new map.
    PutsAndPutAll(Option<i32>),
    /// The names are the iteration order of a map that was copied so.
    Map(Copying),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Copying {
    /// `new HashMap<>(map)`
    Constructor,
    /// `new HashMap<>()` and `putAll(map)`
    PutAll,
}

/// A call after which the order can be another. A `put` for a name that the map has and a
/// `remove` for one that it has not are none.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Step {
    Copy(Copying),
    Put(String),
    PutAll(Vec<String>),
    Remove(String),
    Clear,
}

// Equivalence: EQH-INFO-ORDER
#[derive(Clone, Debug)]
pub(super) struct InfoOrder {
    source: Source,
    /// The names for `source`. None: those of the attribute map, in its order. That map must
    /// not get other names before `edit` has been called.
    names: Option<Arc<Vec<String>>>,
    steps: Vec<Step>,
    order: OnceLock<Arc<Vec<String>>>,
}

impl Default for InfoOrder {
    /// The order of a new map.
    fn default() -> Self {
        Self::of_source(Source::Puts(None))
    }
}

impl InfoOrder {
    fn of_source(source: Source) -> Self {
        Self {
            source,
            names: None,
            steps: Vec::new(),
            order: OnceLock::new(),
        }
    }

    /// A map with this initial capacity received the names of the attribute map one by one,
    /// and a builder copied it.
    pub(super) fn decoded(initial_capacity: Option<i32>) -> Self {
        Self::of_source(Source::PutsAndPutAll(initial_capacity))
    }

    /// The map is copied into a new one.
    pub(super) fn copy(&mut self, how: Copying) {
        if let Some(order) = self.order.take() {
            *self = Self {
                names: Some(order),
                ..Self::of_source(Source::Map(how))
            };
        } else {
            self.steps.push(Step::Copy(how));
        }
    }

    /// Record a call that changes the names. `map` is the attribute map before the change.
    pub(super) fn edit(&mut self, map: Option<&VariantAttributes>, step: Step) {
        self.names.get_or_insert_with(|| {
            let names = map.into_iter().flat_map(VariantAttributes::keys);
            Arc::new(names.map(str::to_owned).collect())
        });
        self.order = OnceLock::new();
        self.steps.push(step);
    }

    /// The names in Java's order. `map` is the attribute map.
    pub(super) fn list(&self, map: Option<&VariantAttributes>) -> &[String] {
        self.order.get_or_init(|| match &self.names {
            Some(names) => self.recall(names.iter().map(String::as_str)),
            None => map.map_or_else(Arc::default, |map| self.recall(map.keys())),
        })
    }

    fn traverse<'a>(&'a self, names: impl ExactSizeIterator<Item = &'a str>) -> Vec<String> {
        let mut map = match self.source {
            Source::Puts(n) => puts(n, names),
            Source::PutsAndPutAll(n) => copied(puts(n, names), Copying::PutAll),
            Source::Map(how) => copy_of(names.map(|name| (name, ())), how),
        };
        for step in &self.steps {
            match step {
                Step::Copy(how) => map = copied(map, *how),
                Step::Put(name) => {
                    map.put(name, ());
                }
                Step::PutAll(names) => map.put_all(names.iter().map(|name| (name.as_str(), ()))),
                Step::Remove(name) => {
                    map.remove(&name.as_str());
                }
                Step::Clear => map.clear(),
            }
        }
        map.into_iter().map(|(name, ())| name.to_owned()).collect()
    }

    /// The records of a file repeat the same names and the same calls, so each thread keeps the
    /// orders it found.
    fn recall<'a>(
        &'a self,
        names: impl ExactSizeIterator<Item = &'a str> + Clone,
    ) -> Arc<Vec<String>> {
        struct Known {
            source: Source,
            names: Vec<String>,
            steps: Vec<Step>,
            order: Arc<Vec<String>>,
        }
        const MOST: usize = 1024;
        thread_local! {
            static KNOWN: RefCell<FastHashMap<u64, Known>> = RefCell::default();
        }
        let mut hasher = FastHasher::default();
        self.source.hash(&mut hasher);
        self.steps.hash(&mut hasher);
        for name in names.clone() {
            hasher.write(name.as_bytes());
            hasher.write_usize(name.len());
        }
        let hash = hasher.finish();
        KNOWN.with_borrow_mut(|known| {
            if let Some(found) = known.get(&hash) {
                if found.source == self.source
                    && found.steps == self.steps
                    && names.clone().eq(found.names.iter())
                {
                    return Arc::clone(&found.order);
                }
            }
            if known.len() >= MOST {
                known.clear();
            }
            let order = Arc::new(self.traverse(names.clone()));
            known.insert(
                hash,
                Known {
                    source: self.source,
                    names: names.map(str::to_owned).collect(),
                    steps: self.steps.clone(),
                    order: Arc::clone(&order),
                },
            );
            order
        })
    }
}

fn puts<'a>(initial_capacity: Option<i32>, names: impl Iterator<Item = &'a str>) -> Map<'a> {
    let mut map = initial_capacity.map_or_else(Map::new, |n| {
        Map::with_initial_capacity(n).expect("the capacity is a number of fields")
    });
    for name in names {
        map.put(name, ());
    }
    map
}

fn copied(map: Map<'_>, how: Copying) -> Map<'_> {
    copy_of(map.into_iter(), how)
}

fn copy_of<'a>(entries: impl ExactSizeIterator<Item = (&'a str, ())>, how: Copying) -> Map<'a> {
    match how {
        Copying::Constructor => Map::from_entries(entries),
        Copying::PutAll => {
            let mut map = Map::new();
            map.put_all(entries);
            map
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Copying, InfoOrder, Step};
    use crate::htsjdk::variant::variantcontext::{VariantAttribute, VariantAttributes};

    fn attributes(names: &[&str]) -> VariantAttributes {
        let entry = |name: &&str| ((*name).to_owned(), VariantAttribute::Null);
        names.iter().map(entry).collect()
    }

    /// Nine names with one hash code: a table of 16 buckets grows for them at the ninth, so
    /// their place among other names differs from that in a table of 16.
    #[test]
    fn colliding_names_enlarge_the_table() {
        let pairs = [
            "AaAaAaAa", "AaAaAaBB", "AaAaBBAa", "AaAaBBBB", "AaBBAaAa", "AaBBAaBB",
        ];
        let more = ["AaBBBBAa", "AaBBBBBB", "BBAaAaAa"];
        let names: Vec<_> = pairs.into_iter().chain(more).chain(["DP"]).collect();
        let map = attributes(&names);
        let order = InfoOrder::decoded(None);
        let mut model = java_behavior::hash_map::JavaHashMap::new();
        for name in &names {
            model.put(*name, ());
        }
        let copy = java_behavior::hash_map::JavaHashMap::from_entries(model.into_iter());
        let expected: Vec<_> = copy.into_iter().map(|(name, ())| name).collect();
        assert_eq!(order.list(Some(&map)), expected);
    }

    #[test]
    fn an_evaluated_order_continues_like_an_open_one() {
        let map = attributes(&["DP", "AF", "AC", "AN", "MQ", "QD", "SOR", "FS"]);
        let steps = |mut order: InfoOrder, evaluate: bool| {
            for step in [
                Step::Remove("AC".into()),
                Step::Put("AC".into()),
                Step::Put("X".into()),
            ] {
                order.copy(Copying::Constructor);
                order.edit(Some(&map), step);
                if evaluate {
                    order.list(None);
                }
            }
            order.list(None).to_vec()
        };
        let open = steps(InfoOrder::decoded(None), false);
        assert_eq!(open.len(), 9);
        assert_eq!(open, steps(InfoOrder::decoded(None), true));
    }
}
