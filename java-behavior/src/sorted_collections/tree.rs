// Clean-room unit 07, second writing: java.util.TreeMap and TreeSet.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/sorted_collections.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 07.

//! The shape of the tree: a red-black tree as in Cormen, Leiserson and Rivest, chapter 14.
//!
//! Nothing here compares keys, so nothing here can fail or depend on the ordering.
//!
//! The cells lie in one vector and refer to each other by index. Cell 0 is never in the tree. It
//! stands for every absent link, and it is also the place above the root: the root is its left
//! child. It has no entry and is black, so that looking at an absent cell needs no special case.
//! Its own `parent` may be overwritten at any time and is never read.
//!
//! Besides the tree, the cells form a ring in the order of iteration, closed by cell 0. So the
//! first and the last cell and the neighbours of a cell are found without walking in the tree. The
//! ring has a vector of its own because an iteration is as fast as the links it follows are close.

/// The index of a cell.
pub(super) type Place = u32;

/// The absent cell, and the one above the root.
pub(super) const NOWHERE: Place = 0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Left = 0,
    Right = 1,
}

impl Side {
    /// Where a key belongs that compares like this with the one in a cell (R1); not for zero.
    pub(super) fn towards(order: i32) -> Side {
        if order > 0 {
            Side::Right
        } else {
            Side::Left
        }
    }

    pub(super) fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

struct Cell<K, V> {
    entry: Option<(K, V)>,
    child: [Place; 2],
    parent: Place,
    red: bool,
}

impl<K, V> Cell<K, V> {
    fn new(entry: Option<(K, V)>) -> Self {
        Cell {
            entry,
            child: [NOWHERE; 2],
            parent: NOWHERE,
            red: false,
        }
    }
}

pub(super) struct Tree<K, V> {
    cells: Vec<Cell<K, V>>,
    /// For every cell those before and after it in order.
    ring: Vec<[Place; 2]>,
    /// Cells whose entry has been removed, to be used again.
    vacant: Vec<Place>,
}

impl<K, V> Tree<K, V> {
    pub(super) fn new() -> Self {
        Tree {
            cells: vec![Cell::new(None)],
            ring: vec![[NOWHERE; 2]],
            vacant: Vec::new(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.cells.len() - 1 - self.vacant.len()
    }

    pub(super) fn clear(&mut self) {
        self.cells.truncate(1);
        self.ring.truncate(1);
        self.vacant.clear();
        self.join(NOWHERE, Side::Left, NOWHERE);
        self.line_up(NOWHERE, NOWHERE);
    }

    pub(super) fn root(&self) -> Place {
        self.child(NOWHERE, Side::Left)
    }

    /// `None` for `NOWHERE` only.
    pub(super) fn entry(&self, place: Place) -> Option<&(K, V)> {
        self.cells[place as usize].entry.as_ref()
    }

    pub(super) fn entry_mut(&mut self, place: Place) -> Option<&mut (K, V)> {
        self.cells[place as usize].entry.as_mut()
    }

    pub(super) fn child(&self, place: Place, side: Side) -> Place {
        self.cells[place as usize].child[side as usize]
    }

    fn parent(&self, place: Place) -> Place {
        self.cells[place as usize].parent
    }

    /// On which side of its parent a cell is; the root is on the left of cell 0.
    fn side(&self, place: Place) -> Side {
        if self.child(self.parent(place), Side::Right) == place {
            Side::Right
        } else {
            Side::Left
        }
    }

    fn is_red(&self, place: Place) -> bool {
        self.cells[place as usize].red
    }

    fn set_red(&mut self, place: Place, red: bool) {
        self.cells[place as usize].red = red;
    }

    fn join(&mut self, upper: Place, side: Side, lower: Place) {
        self.cells[upper as usize].child[side as usize] = lower;
        self.cells[lower as usize].parent = upper;
    }

    /// The rotation which exchanges a cell with its parent: the cell goes up, the parent becomes
    /// its child, and the subtree between the two changes over to the parent.
    fn promote(&mut self, place: Place) {
        let side = self.side(place);
        let parent = self.parent(place);
        let side_above = self.side(parent);
        let above = self.parent(parent);
        self.join(parent, side, self.child(place, side.other()));
        self.join(place, side.other(), parent);
        self.join(above, side_above, place);
    }

    /// Makes two cells neighbours in the ring.
    fn line_up(&mut self, left: Place, right: Place) {
        self.ring[left as usize][Side::Right as usize] = right;
        self.ring[right as usize][Side::Left as usize] = left;
    }

    /// The next cell in order towards a side, `NOWHERE` after the last one (R5).
    pub(super) fn neighbour(&self, place: Place, side: Side) -> Place {
        self.ring[place as usize][side as usize]
    }

    /// The first (`Left`) or last (`Right`) cell in order, `NOWHERE` in an empty tree (R5).
    pub(super) fn end(&self, side: Side) -> Place {
        self.neighbour(NOWHERE, side.other())
    }

    /// Adds an entry as a leaf at a free link of `parent` (R2).
    pub(super) fn attach(&mut self, parent: Place, side: Side, entry: (K, V)) -> Place {
        let place = self.vacant.pop().unwrap_or_else(|| {
            let place = as_place(self.cells.len());
            self.cells.push(Cell::new(None));
            self.ring.push([NOWHERE; 2]);
            place
        });
        let cell = &mut self.cells[place as usize];
        cell.entry = Some(entry);
        cell.child = [NOWHERE; 2];
        cell.red = true;
        // A leaf comes directly before or after its parent.
        let beyond = self.neighbour(parent, side);
        match side {
            Side::Left => {
                self.line_up(beyond, place);
                self.line_up(place, parent);
            }
            Side::Right => {
                self.line_up(parent, place);
                self.line_up(place, beyond);
            }
        }
        self.join(parent, side, place);
        self.repair_red_pair(place);
        place
    }

    /// R2: `low` is red; no red cell may have a red parent, and the root is black.
    fn repair_red_pair(&mut self, mut low: Place) {
        loop {
            let parent = self.parent(low);
            if !self.is_red(parent) {
                break;
            }
            // A red cell is not the root, so there is a grandparent.
            let grandparent = self.parent(parent);
            let side = self.side(parent);
            let uncle = self.child(grandparent, side.other());
            self.set_red(grandparent, true);
            if self.is_red(uncle) {
                self.set_red(parent, false);
                self.set_red(uncle, false);
                low = grandparent;
                continue;
            }
            let middle = if self.side(low) == side {
                parent
            } else {
                self.promote(low);
                low
            };
            self.promote(middle);
            self.set_red(middle, false);
            break;
        }
        self.set_red(self.root(), false);
    }

    /// Whether a cell has two children. `detach` then moves the entry of its right neighbour into
    /// the cell, and frees the cell of that neighbour instead.
    pub(super) fn is_fork(&self, place: Place) -> bool {
        !self.cells[place as usize].child.contains(&NOWHERE)
    }

    /// Takes the entry of a cell out of the tree (R3); `None` for `NOWHERE`.
    pub(super) fn detach(&mut self, place: Place) -> Option<(K, V)> {
        let entry = self.cells[place as usize].entry.take()?;
        let mut gone = place;
        if self.is_fork(place) {
            gone = self.neighbour(place, Side::Right);
            self.cells[place as usize].entry = self.cells[gone as usize].entry.take();
        }
        let [before, after] = self.ring[gone as usize];
        self.line_up(before, after);
        let [left, right] = self.cells[gone as usize].child;
        let heir = if left != NOWHERE { left } else { right };
        let parent = self.parent(gone);
        let side = self.side(gone);
        self.join(parent, side, heir);
        if !self.is_red(gone) {
            self.repair_deficit(heir, parent, side);
        }
        self.vacant.push(gone);
        Some(entry)
    }

    /// R3: every path through `place`, which may be absent and is on this side of `parent`, has
    /// one black cell less than the paths beside it.
    fn repair_deficit(&mut self, mut place: Place, mut parent: Place, mut side: Side) {
        while parent != NOWHERE && !self.is_red(place) {
            // The paths beside `place` have a black cell more, so the sibling exists.
            let mut sibling = self.child(parent, side.other());
            if self.is_red(sibling) {
                self.promote(sibling);
                self.set_red(sibling, false);
                self.set_red(parent, true);
                sibling = self.child(parent, side.other());
            }
            let near = self.child(sibling, side);
            let mut far = self.child(sibling, side.other());
            if !self.is_red(near) && !self.is_red(far) {
                self.set_red(sibling, true);
                place = parent;
                parent = self.parent(place);
                side = self.side(place);
                continue;
            }
            if !self.is_red(far) {
                self.promote(near);
                far = sibling;
                sibling = near;
            }
            self.promote(sibling);
            self.set_red(sibling, self.is_red(parent));
            self.set_red(parent, false);
            self.set_red(far, false);
            return;
        }
        self.set_red(place, false);
    }

    /// Replaces the content by entries which are taken to be in order (R4).
    pub(super) fn load(&mut self, entries: impl Iterator<Item = (K, V)>) {
        self.clear();
        self.cells
            .extend(entries.map(|entry| Cell::new(Some(entry))));
        // Cell i now holds the i-th entry; only the links and colours are missing.
        let end = as_place(self.cells.len());
        let red_level = end.ilog2();
        let root = self.arrange(1, end, 0, red_level);
        self.join(NOWHERE, Side::Left, root);
        self.ring.resize(self.cells.len(), [NOWHERE; 2]);
        for place in 1..end {
            self.line_up(place - 1, place);
        }
        self.line_up(end - 1, NOWHERE);
    }

    /// R4: links the cells `from..to` below their lower median and returns that cell.
    fn arrange(&mut self, from: Place, to: Place, level: u32, red_level: u32) -> Place {
        if from == to {
            return NOWHERE;
        }
        let middle = from + (to - from - 1) / 2;
        let left = self.arrange(from, middle, level + 1, red_level);
        let right = self.arrange(middle + 1, to, level + 1, red_level);
        self.join(middle, Side::Left, left);
        self.join(middle, Side::Right, right);
        self.set_red(middle, level == red_level);
        middle
    }

    pub(super) fn iter(&self) -> Entries<'_, K, V> {
        Entries {
            tree: self,
            next: [self.end(Side::Left), self.end(Side::Right)],
            remaining: self.len(),
        }
    }
}

/// More cells than a `Place` can number are more entries than `size()` in Java can count.
fn as_place(index: usize) -> Place {
    Place::try_from(index).expect("a sorted collection holds fewer than 2^32 entries")
}

/// The entries in order, from both ends.
pub(super) struct Entries<'a, K, V> {
    tree: &'a Tree<K, V>,
    /// The next cell from the left and the next one from the right.
    next: [Place; 2],
    remaining: usize,
}

impl<'a, K, V> Entries<'a, K, V> {
    fn take_from(&mut self, end: Side) -> Option<(&'a K, &'a V)> {
        self.remaining = self.remaining.checked_sub(1)?;
        let place = self.next[end as usize];
        self.next[end as usize] = self.tree.neighbour(place, end.other());
        self.tree.entry(place).map(|(key, value)| (key, value))
    }
}

impl<'a, K, V> Iterator for Entries<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        self.take_from(Side::Left)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl<K, V> DoubleEndedIterator for Entries<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.take_from(Side::Right)
    }
}

impl<K, V> ExactSizeIterator for Entries<'_, K, V> {}
