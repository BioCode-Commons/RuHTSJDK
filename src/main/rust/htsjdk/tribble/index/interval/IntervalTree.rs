/*
 * Copyright (c) 2007-2010 by The Broad Institute, Inc. and the Massachusetts Institute of Technology.
 * All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL), Version 2.1 which
 * is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR WARRANTIES OF
 * ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING, WITHOUT LIMITATION, WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT
 * OR OTHER DEFECTS, WHETHER OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR
 * RESPECTIVE TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES OF
 * ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES, ECONOMIC
 * DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER THE BROAD OR MIT SHALL
 * BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT SHALL KNOW OF THE POSSIBILITY OF THE
 * FOREGOING.
 */

//! Augmented red-black tree used by the Tribble interval index. Duplicate
//! starts descend to the left. Both lookups and index output visit a node
//! before its left and right subtrees, so the rotation order is observable.
#![allow(non_snake_case)]

use super::Interval;
use std::{collections::HashMap, fmt};

const NIL: usize = 0;
const LEFT: usize = 0;
const RIGHT: usize = 1;

#[derive(Clone, Debug)]
struct Node {
    interval: Interval,
    parent: usize,
    children: [usize; 2],
    red: bool,
    min: i32,
    max: i32,
}

impl Node {
    // Java package-local Node.store has no caller in the index writer.
    // The arena index is the receiver, including the shared NIL slot.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "standalone Java node serializer")
    )]
    fn store(nodes: &[Self], id: usize, out: &mut impl std::io::Write) -> std::io::Result<()> {
        if id == NIL {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "java.lang.NullPointerException",
            ));
        }
        let node = &nodes[id];
        for value in [node.interval.start, node.interval.end, node.min, node.max] {
            out.write_all(&value.to_be_bytes())?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct IntervalTree {
    root: usize,
    // Arena links remain stable as the vector grows. Slot zero is the shared
    // black leaf. Its unused coordinate pair is never returned to callers.
    nodes: Vec<Node>,
}

impl Default for IntervalTree {
    fn default() -> Self {
        Self::new()
    }
}

impl IntervalTree {
    pub fn new() -> Self {
        Self {
            root: NIL,
            nodes: vec![Node {
                interval: Interval::new(0, 0),
                parent: NIL,
                children: [NIL; 2],
                red: false,
                min: i32::MAX,
                max: i32::MIN,
            }],
        }
    }

    pub fn insert(&mut self, interval: Interval) {
        let mut current = self.root;
        let mut parent = NIL;
        let mut side = LEFT;
        while current != NIL {
            parent = current;
            side = usize::from(interval.start > self.nodes[current].interval.start);
            current = self.nodes[current].children[side];
        }
        let id = self.nodes.len();
        self.nodes.push(Node {
            min: interval.start,
            max: interval.end,
            interval,
            parent,
            children: [NIL; 2],
            red: true,
        });
        if parent == NIL {
            self.root = id;
        } else {
            self.nodes[parent].children[side] = id;
            self.update_ancestors(parent);
        }
        self.rebalance(id);
    }

    fn update_ancestors(&mut self, mut id: usize) {
        while id != NIL {
            let [left, right] = self.nodes[id].children;
            self.nodes[id].min = self.nodes[left]
                .min
                .min(self.nodes[right].min)
                .min(self.nodes[id].interval.start);
            self.nodes[id].max = self.nodes[left]
                .max
                .max(self.nodes[right].max)
                .max(self.nodes[id].interval.end);
            id = self.nodes[id].parent;
        }
    }

    // Promote the specified child, transferring its inside subtree to id.
    fn rotate(&mut self, id: usize, side: usize) {
        let parent = self.nodes[id].parent;
        let child = self.nodes[id].children[side];
        let inner = self.nodes[child].children[1 - side];
        self.nodes[id].children[side] = inner;
        if inner != NIL {
            self.nodes[inner].parent = id;
        }
        self.nodes[child].parent = parent;
        if parent == NIL {
            self.root = child;
        } else {
            let old_side = usize::from(self.nodes[parent].children[RIGHT] == id);
            self.nodes[parent].children[old_side] = child;
        }
        self.nodes[child].children[1 - side] = id;
        self.nodes[id].parent = child;
        self.update_ancestors(id);
    }

    fn rebalance(&mut self, mut id: usize) {
        while id != self.root {
            let parent = self.nodes[id].parent;
            if !self.nodes[parent].red {
                break;
            }
            let grandparent = self.nodes[parent].parent;
            let side = usize::from(self.nodes[grandparent].children[RIGHT] == parent);
            let uncle = self.nodes[grandparent].children[1 - side];
            if self.nodes[uncle].red {
                self.nodes[parent].red = false;
                self.nodes[uncle].red = false;
                self.nodes[grandparent].red = true;
                id = grandparent;
            } else {
                if id == self.nodes[parent].children[1 - side] {
                    id = parent;
                    self.rotate(id, 1 - side);
                }
                let promoted = self.nodes[id].parent;
                self.nodes[promoted].red = false;
                self.nodes[grandparent].red = true;
                self.rotate(grandparent, side);
            }
        }
        self.nodes[self.root].red = false;
    }

    /// Running insertion count, excluding the shared leaf.
    pub fn getSize(&self) -> i32 {
        (self.nodes.len() - 1) as i32
    }

    /// Recount by traversing the current links.
    pub fn size(&self) -> i32 {
        fn count(nodes: &[Node], id: usize) -> i32 {
            if id == NIL {
                return 0;
            }
            let [left, right] = nodes[id].children;
            1_i32
                .wrapping_add(count(nodes, left))
                .wrapping_add(count(nodes, right))
        }
        count(&self.nodes, self.root)
    }

    fn visit(&self, id: usize, query: Option<&Interval>, visit: &mut impl FnMut(usize)) {
        if id == NIL {
            return;
        }
        let node = &self.nodes[id];
        if query.is_none_or(|q| node.interval.overlaps(q)) {
            visit(id);
        }
        let [left, right] = node.children;
        if left != NIL && query.is_none_or(|q| self.nodes[left].max >= q.start) {
            self.visit(left, query, visit);
        }
        if right != NIL && query.is_none_or(|q| self.nodes[right].min <= q.end) {
            self.visit(right, query, visit);
        }
    }

    pub fn findOverlapping(&self, interval: &Interval) -> Vec<&Interval> {
        let mut matches = Vec::new();
        self.visit(self.root, Some(interval), &mut |id| {
            matches.push(&self.nodes[id].interval)
        });
        matches
    }

    pub fn getIntervals(&self) -> Vec<&Interval> {
        let mut intervals = Vec::with_capacity(self.nodes.len() - 1);
        self.visit(self.root, None, &mut |id| {
            intervals.push(&self.nodes[id].interval)
        });
        intervals
    }

    // Keep node identities for block consolidation even when two intervals
    // have equal coordinates but refer to different parts of the file.
    pub(super) fn overlapping_nodes(&self, interval: &Interval) -> Vec<usize> {
        let mut ids = Vec::new();
        self.visit(self.root, Some(interval), &mut |id| ids.push(id));
        ids
    }

    pub(super) fn interval(&self, id: usize) -> &Interval {
        &self.nodes[id].interval
    }

    pub(super) fn block_mut(&mut self, id: usize) -> Option<&mut super::super::Block> {
        self.nodes[id].interval.getBlockMut()
    }

    /// Check both color invariants and the exact cached coordinate bounds
    /// in one bottom-up pass.
    pub fn isValid(&self) -> bool {
        fn validate(nodes: &[Node], id: usize) -> Option<(usize, i32, i32)> {
            if id == NIL {
                return Some((0, i32::MAX, i32::MIN));
            }
            let node = &nodes[id];
            let [left, right] = node.children;
            if node.red && (nodes[left].red || nodes[right].red) {
                return None;
            }
            let (lh, lmin, lmax) = validate(nodes, left)?;
            let (rh, rmin, rmax) = validate(nodes, right)?;
            let min = node.interval.start.min(lmin).min(rmin);
            let max = node.interval.end.max(lmax).max(rmax);
            (lh == rh && min == node.min && max == node.max).then_some((
                lh + usize::from(!node.red),
                min,
                max,
            ))
        }
        !self.nodes[NIL].red
            && !self.nodes[self.root].red
            && validate(&self.nodes, self.root).is_some()
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for IntervalTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.root == NIL {
            return f.write_str("nil");
        }
        // LinkedHashMap in Node.toString assigns IDs by coordinate equality
        // and reserves a single key for all null leaf intervals.
        let mut keys = HashMap::new();
        let mut order = Vec::new();
        let mut key = |id: usize| {
            let value = (id != NIL).then_some(&self.nodes[id].interval);
            *keys.entry(value).or_insert_with(|| {
                order.push(value);
                order.len() - 1
            })
        };
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if id == NIL {
                writeln!(f, "nil")?;
                continue;
            }
            let [left, right] = self.nodes[id].children;
            let (current, l, r) = (key(id), key(left), key(right));
            writeln!(f, "{current} -> {l} , {r}")?;
            stack.extend([right, left]);
        }
        writeln!(f)?;
        for (id, interval) in order.into_iter().enumerate() {
            match interval {
                Some(interval) => writeln!(f, "{id} = {interval}")?,
                None => writeln!(f, "{id} = null")?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;

    #[test]
    fn stores_interval_and_subtree_extrema_in_java_byte_order() {
        let mut tree = IntervalTree::new();
        tree.insert(Interval::new(0x01020304, 0x11121314));
        tree.insert(Interval::new(-21, -2));
        tree.insert(Interval::new(0x21222324, i32::MAX));
        let mut bytes = Vec::new();
        Node::store(&tree.nodes, tree.root, &mut bytes).unwrap();
        assert_eq!(
            bytes,
            [
                0x01, 0x02, 0x03, 0x04, 0x11, 0x12, 0x13, 0x14, 0xff, 0xff, 0xff, 0xeb, 0x7f, 0xff,
                0xff, 0xff,
            ]
        );
    }

    #[test]
    fn nil_has_no_interval_and_failed_writes_leave_the_prefix() {
        let mut tree = IntervalTree::new();
        let mut bytes = Vec::new();
        let failure = Node::store(&tree.nodes, NIL, &mut bytes).unwrap_err();
        assert_eq!(failure.to_string(), "java.lang.NullPointerException");
        assert!(bytes.is_empty());

        tree.insert(Interval::new(3, 7));
        let mut small = [0; 6];
        assert!(Node::store(&tree.nodes, tree.root, &mut small.as_mut_slice()).is_err());
        assert_eq!(small, [0, 0, 0, 3, 0, 0]);
    }
}
