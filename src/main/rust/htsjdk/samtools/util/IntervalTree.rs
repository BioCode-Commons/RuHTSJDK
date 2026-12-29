/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! End-inclusive interval keys in an augmented red-black tree.
//! Nodes are shared handles. Parent links are weak to avoid reference cycles.
//! A handle remains valid across rotations, updates and iterator removals.
#![allow(non_snake_case)]

use std::cell::RefCell;
use std::cmp::Ordering;
use std::fmt;
use std::ops::ControlFlow;
use std::rc::{Rc, Weak};

type Link<V> = Option<IntervalTreeNode<V>>;
const LEFT: usize = 0;
const RIGHT: usize = 1;

struct NodeData<V> {
    parent: Weak<RefCell<NodeData<V>>>,
    children: [Link<V>; 2],
    start: i32,
    end: i32,
    value: Option<V>,
    size: i32,
    max_end: i32,
    black: bool,
}

/// Java IntervalTree.Node. Cloning a node retains the same entry.
pub struct IntervalTreeNode<V>(Rc<RefCell<NodeData<V>>>);

impl<V> Clone for IntervalTreeNode<V> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<V> PartialEq for IntervalTreeNode<V> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl<V> Eq for IntervalTreeNode<V> {}

impl<V> IntervalTreeNode<V> {
    pub const HAS_LESSER_PART: i32 = 1;
    pub const HAS_OVERLAPPING_PART: i32 = 2;
    pub const HAS_GREATER_PART: i32 = 4;
    pub const IS_ADJACENT_AND_EMPTY: i32 = 0;
    pub const IS_STRICTLY_LESS: i32 = Self::HAS_LESSER_PART;
    pub const IS_SUBSET: i32 = Self::HAS_OVERLAPPING_PART;
    pub const IS_LEFT_OVERHANGING_OVERLAPPER: i32 =
        Self::HAS_LESSER_PART | Self::HAS_OVERLAPPING_PART;
    pub const IS_STRICTLY_GREATER: i32 = Self::HAS_GREATER_PART;
    pub const IS_RIGHT_OVERHANGING_OVERLAPPER: i32 =
        Self::HAS_GREATER_PART | Self::HAS_OVERLAPPING_PART;
    pub const IS_SUPERSET: i32 =
        Self::HAS_LESSER_PART | Self::HAS_OVERLAPPING_PART | Self::HAS_GREATER_PART;

    fn new(start: i32, end: i32, value: Option<V>, black: bool) -> Self {
        Self(Rc::new(RefCell::new(NodeData {
            parent: Weak::new(),
            children: [None, None],
            start,
            end,
            value,
            black,
            size: 1,
            max_end: end,
        })))
    }

    pub fn getStart(&self) -> i32 {
        self.0.borrow().start
    }
    pub fn getEnd(&self) -> i32 {
        self.0.borrow().end
    }
    pub fn getLength(&self) -> i32 {
        self.getEnd().wrapping_sub(self.getStart()).wrapping_add(1)
    }

    pub fn getRelationship(&self, interval: &Self) -> i32 {
        let mut result = 0;
        if self.getStart() < interval.getStart() {
            result |= Self::HAS_LESSER_PART;
        }
        if self.getEnd() > interval.getEnd() {
            result |= Self::HAS_GREATER_PART;
        }
        if self.overlaps(interval.getStart(), interval.getEnd()) {
            result |= Self::HAS_OVERLAPPING_PART;
        }
        result
    }

    pub fn isAdjacent(&self, interval: &Self) -> bool {
        self.getStart() == interval.getEnd().wrapping_add(1)
            || self.getEnd().wrapping_add(1) == interval.getStart()
    }

    /// Java null maps to None. Use a shared value type when reference identity matters.
    pub fn getValue(&self) -> Option<V>
    where
        V: Clone,
    {
        self.0.borrow().value.clone()
    }

    pub fn setValue(&self, value: impl Into<Option<V>>) -> Option<V> {
        std::mem::replace(&mut self.0.borrow_mut().value, value.into())
    }

    pub fn getSize(&self) -> i32 {
        self.0.borrow().size
    }
    pub fn getMaxEnd(&self) -> i32 {
        self.0.borrow().max_end
    }
    pub fn getLeft(&self) -> Link<V> {
        self.child(LEFT)
    }
    pub fn getRight(&self) -> Link<V> {
        self.child(RIGHT)
    }
    pub fn getNext(&self) -> Link<V> {
        self.neighbor(RIGHT)
    }
    pub fn getPrev(&self) -> Link<V> {
        self.neighbor(LEFT)
    }
    pub fn wasRemoved(&self) -> bool {
        self.getSize() == 0
    }

    fn parent(&self) -> Link<V> {
        self.0.borrow().parent.upgrade().map(Self)
    }
    fn child(&self, side: usize) -> Link<V> {
        self.0.borrow().children[side].clone()
    }
    fn set_child(&self, side: usize, child: Link<V>) {
        if let Some(node) = &child {
            node.0.borrow_mut().parent = Rc::downgrade(&self.0);
        }
        self.0.borrow_mut().children[side] = child;
    }
    fn side(&self, child: &Self) -> usize {
        usize::from(self.0.borrow().children[RIGHT].as_ref() == Some(child))
    }
    fn black(&self) -> bool {
        self.0.borrow().black
    }
    fn set_black(&self, black: bool) {
        self.0.borrow_mut().black = black;
    }
    fn red_child(&self, side: usize) -> bool {
        self.child(side).is_some_and(|node| !node.black())
    }
    fn overlaps(&self, start: i32, end: i32) -> bool {
        self.getStart() <= end && start <= self.getEnd()
    }
    fn key(&self) -> (i32, i32) {
        (self.getStart(), self.getEnd())
    }
    fn rank(&self) -> i32 {
        self.getLeft().map_or(0, |left| left.getSize())
    }
    fn extreme(mut self, side: usize) -> Self {
        while let Some(child) = self.child(side) {
            self = child;
        }
        self
    }
    fn neighbor(&self, side: usize) -> Link<V> {
        if let Some(child) = self.child(side) {
            return Some(child.extreme(1 - side));
        }
        self.ancestor(side)
    }
    fn ancestor(&self, side: usize) -> Link<V> {
        let mut current = self.clone();
        while let Some(parent) = current.parent() {
            if parent.side(&current) != side {
                return Some(parent);
            }
            current = parent;
        }
        None
    }
    fn next_overlapper(&self, start: i32, end: i32) -> Link<V> {
        let mut node = self.clone();
        loop {
            if let Some(right) = node.getRight().filter(|child| child.getMaxEnd() >= start) {
                node = right;
                while let Some(left) = node.getLeft().filter(|child| child.getMaxEnd() >= start) {
                    node = left;
                }
            } else {
                node = node.ancestor(RIGHT)?;
            }
            if node.getStart() > end {
                return None;
            }
            if node.getEnd() >= start {
                return Some(node);
            }
        }
    }

    fn metrics(&self) -> (i32, i32) {
        let data = self.0.borrow();
        let mut size = 1;
        let mut max_end = data.end;
        for child in data.children.iter().flatten() {
            size += child.getSize();
            max_end = max_end.max(child.getMaxEnd());
        }
        (size, max_end)
    }
    fn refresh(&self) {
        let (size, max_end) = self.metrics();
        let mut data = self.0.borrow_mut();
        data.size = size;
        data.max_end = max_end;
    }
    fn refresh_up(&self) {
        let mut current = Some(self.clone());
        while let Some(node) = current {
            node.refresh();
            current = node.parent();
        }
    }
}

impl<V> NodeData<V> {
    // Equivalence: EQH-OVERLAP-WALK
    /// Pass each node of this subtree that overlaps the range to `visit`, in key order, until it
    /// returns `Break`.
    fn visit_overlappers<B>(
        &self,
        start: i32,
        end: i32,
        visit: &mut impl FnMut(&Self) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        if self.max_end < start {
            return ControlFlow::Continue(());
        }
        let descend = |side: usize, visit: &mut _| match &self.children[side] {
            Some(child) => child.0.borrow().visit_overlappers(start, end, visit),
            None => ControlFlow::Continue(()),
        };
        descend(LEFT, visit)?;
        if self.start > end {
            return ControlFlow::Continue(());
        }
        if self.end >= start {
            visit(self)?;
        }
        descend(RIGHT, visit)
    }
}

impl<V: fmt::Display> fmt::Display for IntervalTreeNode<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let node = self.0.borrow();
        write!(f, "Node({},{},", node.start, node.end)?;
        match &node.value {
            Some(v) => write!(f, "{v}")?,
            None => f.write_str("null")?,
        }
        write!(f, ",{},{},{})", node.size, node.max_end, node.black)
    }
}

impl<V: fmt::Display> IntervalTreeNode<V> {
    pub fn toString(&self) -> String {
        self.to_string()
    }
    pub fn checkMaxEnd(&self) -> Result<(), String> {
        let expected = self.metrics().1;
        if self.getMaxEnd() != expected {
            return Err(format!(
                "Max end mismatch {} vs {expected}: {self}",
                self.getMaxEnd()
            ));
        }
        for child in self.0.borrow().children.iter().flatten() {
            child.checkMaxEnd()?;
        }
        Ok(())
    }
    pub fn printNode(&self) {
        self.print("", "root: ");
    }
    fn print(&self, padding: &str, tag: &str) {
        println!("{padding}{tag} {self}");
        let next = format!("{padding}  ");
        if let Some(left) = self.getLeft() {
            left.print(&next, "left: ");
        }
        if let Some(right) = self.getRight() {
            right.print(&next, "right:");
        }
    }
}

/// Keys are ordered by start, then end. All ranges include both endpoints.
/// Structural mutations use shared handles to preserve Java iterator semantics.
pub struct IntervalTree<V> {
    root: RefCell<Link<V>>,
    sentinel: RefCell<Option<V>>,
}

impl<V> Default for IntervalTree<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> IntervalTree<V> {
    pub fn new() -> Self {
        Self {
            root: RefCell::new(None),
            sentinel: RefCell::new(None),
        }
    }
    fn root(&self) -> Link<V> {
        self.root.borrow().clone()
    }
    pub fn size(&self) -> i32 {
        self.root().map_or(0, |root| root.getSize())
    }
    pub fn clear(&self) {
        self.root.replace(None);
    }
    pub fn setSentinel(&self, sentinel: impl Into<Option<V>>) -> Option<V> {
        self.sentinel.replace(sentinel.into())
    }

    pub fn find(&self, start: i32, end: i32) -> Link<V> {
        let mut cursor = self.root();
        while let Some(node) = cursor {
            cursor = match (start, end).cmp(&node.key()) {
                Ordering::Less => node.getLeft(),
                Ordering::Equal => return Some(node),
                Ordering::Greater => node.getRight(),
            };
        }
        None
    }

    pub fn findByIndex(&self, mut index: i32) -> Link<V> {
        let mut cursor = self.root();
        while let Some(node) = cursor {
            let rank = node.rank();
            cursor = match index.cmp(&rank) {
                Ordering::Less => node.getLeft(),
                Ordering::Equal => return Some(node),
                Ordering::Greater => {
                    index -= rank + 1;
                    node.getRight()
                }
            };
        }
        None
    }

    pub fn getIndex(&self, start: i32, end: i32) -> i32 {
        let mut cursor = self.root();
        let mut index = 0;
        while let Some(node) = cursor {
            cursor = match (start, end).cmp(&node.key()) {
                Ordering::Less => node.getLeft(),
                Ordering::Equal => return index + node.rank(),
                Ordering::Greater => {
                    index += node.rank() + 1;
                    node.getRight()
                }
            };
        }
        -1
    }

    pub fn min(&self) -> Link<V> {
        self.root().map(|n| n.extreme(LEFT))
    }
    pub fn max(&self) -> Link<V> {
        self.root().map(|n| n.extreme(RIGHT))
    }

    /// Java min(int, int) finds the least key greater than or equal to the query.
    pub fn minFrom(&self, start: i32, end: i32) -> Link<V> {
        self.bound((start, end), RIGHT)
    }
    /// Java max(int, int) finds the greatest key less than or equal to the query.
    pub fn maxFrom(&self, start: i32, end: i32) -> Link<V> {
        self.bound((start, end), LEFT)
    }

    fn bound(&self, key: (i32, i32), direction: usize) -> Link<V> {
        let mut candidate = None;
        let mut cursor = self.root();
        while let Some(node) = cursor {
            let order = key.cmp(&node.key());
            if order == Ordering::Equal {
                return Some(node);
            }
            let side = usize::from(order == Ordering::Greater);
            cursor = node.child(side);
            if side != direction {
                candidate = Some(node);
            }
        }
        candidate
    }

    pub fn minOverlapper(&self, start: i32, end: i32) -> Link<V> {
        let mut cursor = self.root();
        let mut candidate = None;
        while let Some(node) = cursor.filter(|node| node.getMaxEnd() >= start) {
            if node.overlaps(start, end) {
                cursor = node.getLeft();
                candidate = Some(node);
            } else if let Some(left) = node.getLeft().filter(|left| left.getMaxEnd() >= start) {
                cursor = Some(left);
            } else if node.getStart() > end {
                break;
            } else {
                cursor = node.getRight();
            }
        }
        candidate
    }

    pub fn iterator(&self) -> IntervalTreeIterator<'_, V> {
        IntervalTreeIterator::forward(self, self.min())
    }
    pub fn iteratorFrom(&self, start: i32, end: i32) -> IntervalTreeIterator<'_, V> {
        IntervalTreeIterator::forward(self, self.minFrom(start, end))
    }
    pub fn reverseIterator(&self) -> IntervalTreeIterator<'_, V> {
        IntervalTreeIterator::reverse(self, self.max())
    }
    pub fn reverseIteratorFrom(&self, start: i32, end: i32) -> IntervalTreeIterator<'_, V> {
        IntervalTreeIterator::reverse(self, self.maxFrom(start, end))
    }
    pub fn overlappers(&self, start: i32, end: i32) -> IntervalTreeIterator<'_, V> {
        IntervalTreeIterator::overlap(self, start, end)
    }

    // Equivalence: EQH-OVERLAP-WALK
    /// The values that [`Self::overlappers`] finds, in the same order, without a handle for each
    /// node on the way. The callback must not change the tree.
    pub(super) fn for_each_overlapper(&self, start: i32, end: i32, mut visit: impl FnMut(&V)) {
        let _: ControlFlow<()> = self.visit_overlappers(start, end, |node| {
            node.value.iter().for_each(&mut visit);
            ControlFlow::Continue(())
        });
    }
    // Equivalence: EQH-OVERLAP-WALK
    /// Whether [`Self::minOverlapper`] finds a node.
    pub(super) fn has_overlapper(&self, start: i32, end: i32) -> bool {
        self.visit_overlappers(start, end, |_| ControlFlow::Break(()))
            .is_break()
    }
    fn visit_overlappers<B>(
        &self,
        start: i32,
        end: i32,
        mut visit: impl FnMut(&NodeData<V>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        match &*self.root.borrow() {
            Some(root) => root.0.borrow().visit_overlappers(start, end, &mut visit),
            None => ControlFlow::Continue(()),
        }
    }

    fn replace(&self, node: &IntervalTreeNode<V>, replacement: Link<V>) {
        if let Some(parent) = node.parent() {
            parent.set_child(parent.side(node), replacement);
        } else {
            if let Some(root) = &replacement {
                root.0.borrow_mut().parent = Weak::new();
            }
            self.root.replace(replacement);
        }
    }

    // Promote the child on the given side and repair both cached subtree metrics.
    fn rotate(&self, pivot: &IntervalTreeNode<V>, side: usize) {
        let child = pivot.child(side).expect("rotation needs a child");
        pivot.set_child(side, child.child(1 - side));
        self.replace(pivot, Some(child.clone()));
        child.set_child(1 - side, Some(pivot.clone()));
        pivot.refresh();
        child.refresh();
    }

    fn insert_fixup(&self, mut node: IntervalTreeNode<V>) {
        node.refresh_up();
        while let Some(mut parent) = node.parent().filter(|p| !p.black()) {
            let Some(grandparent) = parent.parent() else {
                break;
            };
            let side = grandparent.side(&parent);
            if let Some(aunt) = grandparent.child(1 - side).filter(|a| !a.black()) {
                parent.set_black(true);
                aunt.set_black(true);
                grandparent.set_black(false);
                node = grandparent;
            } else {
                if parent.side(&node) != side {
                    self.rotate(&parent, 1 - side);
                    parent = node;
                }
                parent.set_black(true);
                grandparent.set_black(false);
                self.rotate(&grandparent, side);
                break;
            }
        }
        if let Some(root) = self.root() {
            root.set_black(true);
        }
    }

    fn remove_fixup(&self, mut parent: IntervalTreeNode<V>, mut node: Link<V>) {
        loop {
            let side = usize::from(node != parent.getLeft());
            let far = 1 - side;
            let Some(mut sibling) = parent.child(far) else {
                break;
            };
            if !sibling.black() {
                sibling.set_black(true);
                parent.set_black(false);
                self.rotate(&parent, far);
                let Some(next) = parent.child(far) else { break };
                sibling = next;
            }
            if !sibling.red_child(LEFT) && !sibling.red_child(RIGHT) {
                sibling.set_black(false);
                if !parent.black() {
                    parent.set_black(true);
                    break;
                }
                let Some(next) = parent.parent() else { break };
                node = Some(parent);
                parent = next;
            } else {
                if !sibling.red_child(far) {
                    if let Some(near) = sibling.child(side) {
                        near.set_black(true);
                    }
                    sibling.set_black(false);
                    self.rotate(&sibling, side);
                    sibling = parent.child(far).expect("promoted sibling");
                }
                sibling.set_black(parent.black());
                parent.set_black(true);
                if let Some(outer) = sibling.child(far) {
                    outer.set_black(true);
                }
                self.rotate(&parent, far);
                break;
            }
        }
    }

    fn remove_node(&self, node: &IntervalTreeNode<V>) -> Result<(), &'static str> {
        if node.wasRemoved() {
            return Err("Entry was already removed.");
        }
        if node.getLeft().is_some() && node.getRight().is_some() {
            let successor = node.getNext().expect("right subtree has a minimum");
            self.remove_node(&successor)?;
            self.replace(node, Some(successor.clone()));
            successor.set_child(LEFT, node.getLeft());
            successor.set_child(RIGHT, node.getRight());
            successor.set_black(node.black());
            successor.refresh_up();
        } else {
            let child = node.getLeft().or_else(|| node.getRight());
            let parent = node.parent();
            self.replace(node, child.clone());
            if let Some(parent) = parent {
                parent.refresh_up();
                if node.black() {
                    self.remove_fixup(parent, child);
                }
            } else if let Some(child) = child {
                child.set_black(true);
            }
        }
        node.0.borrow_mut().size = 0;
        Ok(())
    }
}

impl<V: Clone> IntervalTree<V> {
    pub fn getSentinel(&self) -> Option<V> {
        self.sentinel.borrow().clone()
    }

    /// The previous value for a replacement, or the current sentinel on insertion.
    pub fn put(
        &self,
        start: i32,
        end: i32,
        value: impl Into<Option<V>>,
    ) -> Result<Option<V>, String> {
        if start > end {
            return Err(format!(
                "Start cannot exceed end. (start={start}, end={end})"
            ));
        }
        let value = value.into();
        if let Some(mut parent) = self.root() {
            loop {
                let side = match (start, end).cmp(&parent.key()) {
                    Ordering::Less => LEFT,
                    Ordering::Greater => RIGHT,
                    Ordering::Equal => return Ok(parent.setValue(value)),
                };
                if let Some(child) = parent.child(side) {
                    parent = child;
                } else {
                    let node = IntervalTreeNode::new(start, end, value, false);
                    parent.set_child(side, Some(node.clone()));
                    self.insert_fixup(node);
                    break;
                }
            }
        } else {
            self.root
                .replace(Some(IntervalTreeNode::new(start, end, value, true)));
        }
        Ok(self.getSentinel())
    }

    pub fn remove(&self, start: i32, end: i32) -> Option<V> {
        let Some(node) = self.find(start, end) else {
            return self.getSentinel();
        };
        let value = node.getValue();
        self.remove_node(&node)
            .expect("located node belongs to this tree");
        value
    }
}

impl<V: Clone + PartialEq> IntervalTree<V> {
    /// Apply the remapping function to the incoming value first and the
    /// previous value second. Returning the sentinel removes the entry.
    /// Both arguments can be nullable when the sentinel is non-null.
    pub fn merge(
        &self,
        start: i32,
        end: i32,
        value: impl Into<Option<V>>,
        remap: impl FnOnce(Option<V>, Option<V>) -> Option<V>,
    ) -> Result<Option<V>, String> {
        let value = value.into();
        if value == self.getSentinel() {
            return Err("Values equal to the sentinel value may not be merged".into());
        }
        let previous = self.put(start, end, value.clone())?;
        if previous == self.getSentinel() {
            return Ok(value);
        }
        let merged = remap(value, previous);
        if merged == self.getSentinel() {
            self.remove(start, end);
        } else {
            self.put(start, end, merged.clone())?;
        }
        Ok(merged)
    }
}

impl<V: fmt::Display> IntervalTree<V> {
    pub fn checkMaxEnds(&self) -> Result<(), String> {
        if let Some(root) = self.root() {
            root.checkMaxEnd()?;
        }
        Ok(())
    }
    pub fn printTree(&self) {
        if let Some(root) = self.root() {
            root.printNode();
        }
    }
}

impl<'a, V> IntoIterator for &'a IntervalTree<V> {
    type Item = IntervalTreeNode<V>;
    type IntoIter = IntervalTreeIterator<'a, V>;
    fn into_iter(self) -> Self::IntoIter {
        self.iterator()
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Forward,
    Reverse,
    Overlap(i32, i32),
}

/// Forward, reverse and overlap cursors share the same removal state.
/// Use nextOrError to distinguish exhaustion from concurrent modification.
pub struct IntervalTreeIterator<'a, V> {
    tree: &'a IntervalTree<V>,
    direction: Direction,
    next: Link<V>,
    last: Link<V>,
}

impl<'a, V> IntervalTreeIterator<'a, V> {
    /// Java FwdIterator(Node).
    pub fn forward(tree: &'a IntervalTree<V>, next: Link<V>) -> Self {
        Self {
            tree,
            direction: Direction::Forward,
            next,
            last: None,
        }
    }

    /// Java RevIterator(Node).
    pub fn reverse(tree: &'a IntervalTree<V>, next: Link<V>) -> Self {
        Self {
            tree,
            direction: Direction::Reverse,
            next,
            last: None,
        }
    }

    /// Java OverlapIterator(int, int).
    pub fn overlap(tree: &'a IntervalTree<V>, start: i32, end: i32) -> Self {
        Self {
            tree,
            direction: Direction::Overlap(start, end),
            next: tree.minOverlapper(start, end),
            last: None,
        }
    }

    pub fn hasNext(&self) -> bool {
        self.next.is_some()
    }

    pub fn nextOrError(&mut self) -> Result<IntervalTreeNode<V>, &'static str> {
        let mut current = self.next.clone().ok_or("No next element.")?;
        if current.wasRemoved() {
            let (start, end) = current.key();
            self.next = match self.direction {
                Direction::Forward => self.tree.minFrom(start, end),
                Direction::Reverse => self.tree.maxFrom(start, end),
                Direction::Overlap(..) => return Err("Current element was removed."),
            };
            current = self
                .next
                .clone()
                .ok_or("Current element was removed, and there are no more elements.")?;
        }
        self.next = match self.direction {
            Direction::Forward => current.getNext(),
            Direction::Reverse => current.getPrev(),
            Direction::Overlap(start, end) => current.next_overlapper(start, end),
        };
        self.last = Some(current.clone());
        Ok(current)
    }

    pub fn remove(&mut self) -> Result<(), &'static str> {
        let target = self.last.as_ref().ok_or("No entry to remove.")?;
        self.tree.remove_node(target)?;
        self.last = None;
        Ok(())
    }
}

impl<V> Iterator for IntervalTreeIterator<'_, V> {
    type Item = IntervalTreeNode<V>;
    fn next(&mut self) -> Option<Self::Item> {
        self.nextOrError().ok()
    }
}

/// Java ValuesIterator, preserving the backing cursor's removal behavior.
pub struct IntervalTreeValuesIterator<'a, V>(IntervalTreeIterator<'a, V>);

impl<'a, V: Clone> IntervalTreeValuesIterator<'a, V> {
    pub fn new(source: IntervalTreeIterator<'a, V>) -> Self {
        Self(source)
    }
    pub fn hasNext(&self) -> bool {
        self.0.hasNext()
    }
    pub fn nextOrError(&mut self) -> Result<Option<V>, &'static str> {
        self.0.nextOrError().map(|node| node.getValue())
    }
    pub fn remove(&mut self) -> Result<(), &'static str> {
        self.0.remove()
    }
}

impl<V: Clone> Iterator for IntervalTreeValuesIterator<'_, V> {
    type Item = Option<V>;
    fn next(&mut self) -> Option<Self::Item> {
        self.nextOrError().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_without_handles_finds_the_overlappers_in_their_order() {
        let mut seed = 5_u32;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % n
        };
        for _ in 0..500 {
            let tree = IntervalTree::new();
            for i in 0..random(60) {
                let (start, length) = (random(50) as i32, random(9) as i32);
                if random(4) == 0 {
                    tree.remove(start, start + length);
                } else {
                    tree.put(start, start + length, i).unwrap();
                }
            }
            for _ in 0..40 {
                let start = random(60) as i32 - 3;
                let end = start + random(12) as i32 - 1;
                let expected: Vec<_> = tree
                    .overlappers(start, end)
                    .filter_map(|node| node.getValue())
                    .collect();
                let mut found = Vec::new();
                tree.for_each_overlapper(start, end, |&value| found.push(value));
                assert_eq!(found, expected);
                let any = tree.minOverlapper(start, end).is_some();
                assert_eq!(tree.has_overlapper(start, end), any);
            }
        }
    }
}
