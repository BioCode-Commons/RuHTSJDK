// Clean-room unit 02: iteration order of java.util.HashMap and HashSet.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/hash_map.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 02.

//! The search tree of a crowded bucket (MODEL.md, rules T1 to T9).
//!
//! A crowded bucket keeps its keys twice: in a list, which gives the order of iteration, and in a red-black tree, which
//! decides where the next key goes into that list. The tree is the one of the textbook (Cormen, Leiserson, Rivest, Stein,
//! "Introduction to Algorithms", chapter 13); insertion and deletion with their repairs are the textbook's.
//!
//! Nodes live in one vector and refer to each other by number. `NONE` stands for "no node".

pub(crate) const NONE: u32 = u32::MAX;

pub(crate) struct Node {
    /// Number of the entry which this node stands for.
    pub entry: u32,
    up: u32,
    pub left: u32,
    pub right: u32,
    before: u32,
    pub after: u32,
    red: bool,
}

pub(crate) struct Tree {
    pub nodes: Vec<Node>,
    pub root: u32,
    /// First node of the list.
    pub first: u32,
}

/// Where a new key belongs: below `parent`, on its left or right side. `parent` is `NONE` for the first key.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub parent: u32,
    pub left: bool,
}

impl Tree {
    pub fn with_capacity(n: usize) -> Self {
        Tree { nodes: Vec::with_capacity(n), root: NONE, first: NONE }
    }

    #[inline]
    pub fn node(&self, n: u32) -> &Node {
        &self.nodes[n as usize]
    }

    #[inline]
    fn at(&mut self, n: u32) -> &mut Node {
        &mut self.nodes[n as usize]
    }

    fn is_red(&self, n: u32) -> bool {
        n != NONE && self.node(n).red
    }

    /// While the tree is formed (rule T1): the node goes behind `last`, the end of the list.
    pub fn append(&mut self, entry: u32, place: Place, last: u32) -> u32 {
        self.add(entry, place, last)
    }

    /// Rule T3: a new key goes into the list directly behind the key which becomes its parent, before the tree is repaired;
    /// then the root goes to the front (rule T2).
    pub fn insert(&mut self, entry: u32, place: Place) -> u32 {
        let n = self.add(entry, place, place.parent);
        self.root_to_front();
        n
    }

    fn add(&mut self, entry: u32, place: Place, behind: u32) -> u32 {
        let n = self.nodes.len() as u32;
        let after = if behind == NONE { NONE } else { self.node(behind).after };
        self.nodes.push(Node { entry, up: place.parent, left: NONE, right: NONE, before: behind, after, red: true });
        if behind == NONE {
            self.first = n;
        } else {
            self.at(behind).after = n;
        }
        if after != NONE {
            self.at(after).before = n;
        }
        if place.parent == NONE {
            self.root = n;
        } else if place.left {
            self.at(place.parent).left = n;
        } else {
            self.at(place.parent).right = n;
        }
        self.repair_insertion(n);
        n
    }

    /// Rule T2.
    pub fn root_to_front(&mut self) {
        let r = self.root;
        if r == NONE || self.first == r {
            return;
        }
        self.leave_list(r);
        let f = self.first;
        self.at(r).before = NONE;
        self.at(r).after = f;
        self.at(f).before = r;
        self.first = r;
    }

    fn leave_list(&mut self, n: u32) {
        let (b, a) = (self.node(n).before, self.node(n).after);
        if b == NONE {
            self.first = a;
        } else {
            self.at(b).after = a;
        }
        if a != NONE {
            self.at(a).before = b;
        }
    }

    /// `x` and its child on the other side of `to_left` change ranks.
    fn rotate(&mut self, x: u32, to_left: bool) {
        let y = if to_left { self.node(x).right } else { self.node(x).left };
        let middle = if to_left { self.node(y).left } else { self.node(y).right };
        if to_left {
            self.at(x).right = middle;
        } else {
            self.at(x).left = middle;
        }
        if middle != NONE {
            self.at(middle).up = x;
        }
        let up = self.node(x).up;
        self.replace_child(up, x, y);
        self.at(y).up = up;
        if to_left {
            self.at(y).left = x;
        } else {
            self.at(y).right = x;
        }
        self.at(x).up = y;
    }

    /// `new` takes the place of `old` below `up` (or at the root).
    fn replace_child(&mut self, up: u32, old: u32, new: u32) {
        if up == NONE {
            self.root = new;
        } else if self.node(up).left == old {
            self.at(up).left = new;
        } else {
            self.at(up).right = new;
        }
    }

    fn repair_insertion(&mut self, mut n: u32) {
        loop {
            let p = self.node(n).up;
            if p == NONE || !self.node(p).red {
                break;
            }
            let g = self.node(p).up; // a red node is never the root
            let p_left = self.node(g).left == p;
            let uncle = if p_left { self.node(g).right } else { self.node(g).left };
            if self.is_red(uncle) {
                self.at(p).red = false;
                self.at(uncle).red = false;
                self.at(g).red = true;
                n = g;
                continue;
            }
            let mut top = p;
            if (self.node(p).left == n) != p_left {
                self.rotate(p, p_left);
                top = n;
            }
            self.at(top).red = false;
            self.at(g).red = true;
            self.rotate(g, !p_left);
            break;
        }
        let r = self.root;
        self.at(r).red = false;
    }

    /// Rule T6: `remove` makes a chain of the bucket if this place of the tree is empty: the left child of the root's left child.
    pub fn is_sparse(&self) -> bool {
        let l = if self.root == NONE { NONE } else { self.node(self.root).left };
        l == NONE || self.node(l).left == NONE
    }

    /// Rules T7 and T8. Takes the node out of tree and list. The node with the highest number gets the number `n`; if there is
    /// such a node, its entry is returned so that the caller can tell it.
    pub fn delete(&mut self, n: u32) -> Option<u32> {
        self.leave_list(n);
        if self.node(n).left != NONE && self.node(n).right != NONE {
            let mut s = self.node(n).right;
            while self.node(s).left != NONE {
                s = self.node(s).left;
            }
            self.change_places(n, s);
        }
        let (l, r, up, red) = (self.node(n).left, self.node(n).right, self.node(n).up, self.node(n).red);
        let child = if l != NONE { l } else { r };
        if child != NONE {
            self.at(child).up = up;
        }
        self.replace_child(up, n, child);
        if !red {
            self.repair_deletion(child, up);
        }
        self.nodes.swap_remove(n as usize);
        let old = self.nodes.len() as u32;
        if old == n {
            return None;
        }
        // the node `old` is now called `n`
        let (up, left, right, before, after) = {
            let m = self.node(n);
            (m.up, m.left, m.right, m.before, m.after)
        };
        self.replace_child(up, old, n);
        if left != NONE {
            self.at(left).up = n;
        }
        if right != NONE {
            self.at(right).up = n;
        }
        if before == NONE {
            self.first = n;
        } else {
            self.at(before).after = n;
        }
        if after != NONE {
            self.at(after).before = n;
        }
        Some(self.node(n).entry)
    }

    /// `n` has two children and `s` is the next key: they exchange place and colour in the tree.
    fn change_places(&mut self, n: u32, s: u32) {
        let (n_up, n_left, n_right, n_red) = {
            let m = self.node(n);
            (m.up, m.left, m.right, m.red)
        };
        let (s_up, s_right, s_red) = {
            let m = self.node(s);
            (m.up, m.right, m.red)
        };
        self.replace_child(n_up, n, s);
        {
            let m = self.at(s);
            m.up = n_up;
            m.left = n_left;
            m.right = if s_up == n { n } else { n_right };
            m.red = n_red;
        }
        self.at(n_left).up = s;
        if s_up != n {
            self.at(n_right).up = s;
            self.at(s_up).left = n;
        }
        let m = self.at(n);
        m.up = if s_up == n { s } else { s_up };
        m.left = NONE;
        m.right = s_right;
        m.red = s_red;
        if s_right != NONE {
            self.at(s_right).up = n;
        }
    }

    /// The subtree `x` (maybe empty) below `p` has one black node too few.
    fn repair_deletion(&mut self, mut x: u32, mut p: u32) {
        while p != NONE && !self.is_red(x) {
            let x_left = self.node(p).left == x;
            let mut w = if x_left { self.node(p).right } else { self.node(p).left };
            if self.node(w).red {
                self.at(w).red = false;
                self.at(p).red = true;
                self.rotate(p, x_left);
                w = if x_left { self.node(p).right } else { self.node(p).left };
            }
            let (near, mut far) =
                if x_left { (self.node(w).left, self.node(w).right) } else { (self.node(w).right, self.node(w).left) };
            if !self.is_red(near) && !self.is_red(far) {
                self.at(w).red = true;
                x = p;
                p = self.node(p).up;
                continue;
            }
            if !self.is_red(far) {
                self.at(near).red = false;
                self.at(w).red = true;
                self.rotate(w, !x_left);
                far = w;
                w = near;
            }
            self.at(w).red = self.node(p).red;
            self.at(p).red = false;
            self.at(far).red = false;
            self.rotate(p, x_left);
            return;
        }
        if x != NONE {
            self.at(x).red = false;
        }
    }
}
