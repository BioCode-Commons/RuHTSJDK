//! GFF3 relationship graphs. Each connected component owns its records.
//! Links are arena keys, so retaining a child keeps its parents accessible
//! and dropping the last handle releases the whole component without cycles.
#![allow(non_snake_case)]

use super::{Gff3BaseData, Gff3Feature};
use crate::htsjdk::{
    samtools::util::Locatable,
    tribble::{annotation::Strand, Feature, TribbleException},
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fmt,
    hash::{Hash, Hasher},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

const DERIVES: &str = "Derives_from";
static NEXT_NODE: AtomicU64 = AtomicU64::new(0);
type Data = Rc<Gff3BaseData>;
type Graph = Rc<RefCell<Component>>;
struct Node {
    data: Data,
    parents: Vec<u64>,
    children: Vec<u64>,
    co_features: Vec<u64>,
    roots: Vec<u64>,
}
#[derive(Default)]
struct Component {
    nodes: HashMap<u64, Node>,
    merged_into: Option<Graph>,
}

#[derive(Clone)]
pub struct Gff3FeatureImpl {
    key: u64,
    data: Data,
    graph: Graph,
}

impl Gff3FeatureImpl {
    pub fn new(base_data: Gff3BaseData) -> Self {
        let data = Rc::new(base_data);
        let key = NEXT_NODE.fetch_add(1, Ordering::Relaxed);
        let node = Node {
            data: data.clone(),
            parents: Vec::new(),
            children: Vec::new(),
            co_features: Vec::new(),
            roots: Vec::new(),
        };
        let graph = Component {
            nodes: HashMap::from([(key, node)]),
            merged_into: None,
        };
        Self {
            key,
            data,
            graph: Rc::new(RefCell::new(graph)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn withFields(
        contig: impl Into<String>,
        source: impl Into<String>,
        feature_type: impl Into<String>,
        start: i32,
        end: i32,
        score: f64,
        strand: Strand,
        phase: i32,
        attributes: impl IntoIterator<Item = (String, Vec<String>)>,
    ) -> Result<Self, TribbleException> {
        Ok(Self::new(Gff3BaseData::new(
            contig,
            source,
            feature_type,
            start,
            end,
            score,
            strand,
            phase,
            attributes,
        )?))
    }

    fn component(&self) -> Graph {
        let mut graph = self.graph.clone();
        loop {
            let parent = graph.borrow().merged_into.clone();
            match parent {
                Some(next) => graph = next,
                None => return graph,
            }
        }
    }

    fn join(&self, other: &Self) -> Graph {
        let mut a = self.component();
        let mut b = other.component();
        if !Rc::ptr_eq(&a, &b) {
            if a.borrow().nodes.len() < b.borrow().nodes.len() {
                std::mem::swap(&mut a, &mut b);
            }
            let mut source = b.borrow_mut();
            a.borrow_mut()
                .nodes
                .extend(std::mem::take(&mut source.nodes));
            source.merged_into = Some(a.clone());
        }
        a
    }

    fn linked(&self, select: fn(&Node) -> &[u64]) -> Vec<Self> {
        let graph = self.component();
        let g = graph.borrow();
        select(&g.nodes[&self.key])
            .iter()
            .map(|&key| Self {
                key,
                data: g.nodes[&key].data.clone(),
                graph: graph.clone(),
            })
            .collect()
    }

    // Java sets use the immutable base-data hash, then compare the current
    // graphs. Compare under a shared arena borrow before editing either side.
    fn same_node(graph: &Graph, g: &Component, a: u64, b: u64) -> Result<bool, TribbleException> {
        if a == b {
            return Ok(true);
        }
        if g.nodes[&a].data != g.nodes[&b].data {
            return Ok(false);
        }
        let node = |key| Self {
            key,
            data: g.nodes[&key].data.clone(),
            graph: graph.clone(),
        };
        node(a).checked_equals(&node(b))
    }
    fn has_link(
        graph: &Graph,
        owner: u64,
        select: fn(&Node) -> &[u64],
        candidate: u64,
    ) -> Result<bool, TribbleException> {
        let g = graph.borrow();
        for &key in select(&g.nodes[&owner]) {
            if Self::same_node(graph, &g, key, candidate)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Java builds a LinkedHashSet during flattening. Equal base data on
    // distinct handles forces another comparison of their enclosing graphs.
    fn comparisons(features: Vec<Self>) -> Vec<(Self, Self)> {
        let mut first = HashMap::new();
        let mut pairs = Vec::new();
        for node in features {
            let seen = first
                .entry(node.data.clone())
                .or_insert_with(|| node.clone());
            if seen.key != node.key {
                pairs.push((seen.clone(), node));
            }
        }
        pairs
    }

    // Walk comparison dependencies iteratively. A pair already on the
    // active path is the recursive Java error. A completed pair shared
    // across branches is harmless. Never recurse on the Rust call stack.
    fn check_comparisons(pairs: Vec<(Self, Self)>) -> Result<(), TribbleException> {
        let mut work: Vec<_> = pairs.into_iter().map(|(a, b)| (a, b, false)).collect();
        let mut active = HashSet::new();
        let mut complete = HashSet::new();
        while let Some((a, b, done)) = work.pop() {
            let pair = (a.key.min(b.key), a.key.max(b.key));
            if done {
                active.remove(&pair);
                complete.insert(pair);
            } else if !complete.contains(&pair) {
                if !active.insert(pair) {
                    return Err(Self::recursion_error());
                }
                let mut roots = a.getTopLevelFeatures();
                roots.extend(b.getTopLevelFeatures());
                work.push((a, b, true));
                for root in roots {
                    let mut nodes = vec![root.clone()];
                    nodes.extend(root.collect_descendants()?);
                    for (x, y) in Self::comparisons(nodes) {
                        work.push((x, y, false));
                    }
                }
            }
        }
        Ok(())
    }

    fn checked_equals(&self, other: &Self) -> Result<bool, TribbleException> {
        if self.key == other.key {
            return Ok(true);
        }
        if self.data != other.data {
            return Ok(false);
        }
        Self::check_comparisons(vec![(self.clone(), other.clone())])?;
        Ok(self == other)
    }

    pub(super) fn present_in(&self, others: &[Self]) -> Result<bool, TribbleException> {
        for other in others {
            if self.checked_equals(other)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn recursion_error() -> TribbleException {
        TribbleException::new("java.lang.StackOverflowError")
    }

    /// Fallible equivalent of Java equals for graphs with recursive equality.
    pub fn tryEquals(&self, other: &Self) -> Result<bool, TribbleException> {
        self.checked_equals(other)
    }
    /// Preserve the Java error when malformed relationships form a cycle.
    /// The infallible trait accessor returns an empty list on that error.
    pub fn tryGetAncestors(&self) -> Result<Vec<Self>, TribbleException> {
        self.collect_ancestors(true)
    }
    /// Expose recursive descent and membership errors to the caller.
    /// The infallible accessor returns an empty list on a cycle.
    pub fn tryGetDescendents(&self) -> Result<Vec<Self>, TribbleException> {
        let nodes = self.collect_descendants()?;
        Self::check_comparisons(Self::comparisons(nodes.clone()))?;
        Ok(nodes)
    }
    /// Flatten the graph and report recursive membership errors.
    pub fn tryFlatten(&self) -> Result<Vec<Self>, TribbleException> {
        let mut nodes = vec![self.clone()];
        nodes.extend(self.collect_descendants()?);
        Self::check_comparisons(Self::comparisons(nodes.clone()))?;
        Ok(nodes)
    }
    fn collect_ancestors(&self, checked: bool) -> Result<Vec<Self>, TribbleException> {
        // Resolve each parent's ancestry first so Derives_from can select
        // the matching branch without changing the direct parent set.
        let mut resolved: HashMap<u64, Vec<Self>> = HashMap::new();
        let mut active = HashSet::new();
        let mut work = vec![(self.clone(), false)];
        while let Some((node, ready)) = work.pop() {
            if resolved.contains_key(&node.key) {
                continue;
            }
            let parents = node.getParents();
            if !ready {
                if !active.insert(node.key) {
                    return Err(Self::recursion_error());
                }
                work.push((node, true));
                work.extend(parents.into_iter().map(|p| (p, false)));
                continue;
            }
            active.remove(&node.key);
            let mut ancestors = parents.clone();
            let filter = node.derives_from();
            for p in parents {
                if filter.is_empty() {
                    ancestors.extend(resolved[&p.key].iter().cloned());
                } else {
                    for candidate in p.getParents() {
                        let prior = &resolved[&candidate.key];
                        if candidate.id_in(filter) || prior.iter().any(|a| a.id_in(filter)) {
                            ancestors.push(candidate);
                            ancestors.extend(prior.iter().cloned());
                        }
                    }
                }
            }
            // Two distinct ancestors can become equal after both edges
            // have been attached. The returned LinkedHashSet keeps the first.
            let mut seen: HashMap<i32, Vec<Self>> = HashMap::new();
            let mut unique = Vec::new();
            for p in ancestors {
                let bucket = seen.entry(p.hashCode()).or_default();
                let duplicate = if checked {
                    p.present_in(bucket)?
                } else {
                    bucket.contains(&p)
                };
                if !duplicate {
                    bucket.push(p.clone());
                    unique.push(p);
                }
            }
            resolved.insert(node.key, unique);
        }
        Ok(resolved.remove(&self.key).unwrap_or_default())
    }

    fn collect_descendants(&self) -> Result<Vec<Self>, TribbleException> {
        let mut result = Vec::new();
        let mut seen = HashSet::new();
        let mut active = Vec::new();
        let mut work = vec![(self.clone(), None::<Rc<HashSet<String>>>, 0)];
        while let Some((node, path, depth)) = work.pop() {
            active.truncate(depth);
            if active.contains(&node.key) {
                return Err(Self::recursion_error());
            }
            active.push(node.key);
            let mut children = node.getChildren();
            if let Some(path) = &path {
                children.retain(|child| {
                    child.derives_from().is_empty()
                        || child.derives_from().iter().any(|id| path.contains(id))
                });
            }
            let mut lineage = path.as_deref().cloned().unwrap_or_default();
            if let Some(id) = node.getID() {
                lineage.insert(id.to_owned());
            }
            for child in &children {
                if seen.insert(child.key) {
                    result.push(child.clone());
                }
                if let Some(id) = child.getID() {
                    lineage.insert(id.to_owned());
                }
            }
            let lineage = Rc::new(lineage);
            for child in children.into_iter().rev() {
                if child.hasChildren() {
                    work.push((child, Some(lineage.clone()), depth + 1));
                }
            }
        }
        Ok(result)
    }
    fn derives_from(&self) -> &[String] {
        self.getAttribute(DERIVES)
    }
    fn id_in(&self, ids: &[String]) -> bool {
        self.getID().is_some_and(|id| ids.iter().any(|x| x == id))
    }

    /// When the parent is added after the child, move all existing
    /// descendants from the provisional root to the newly attached roots.
    pub fn addParent(&self, parent: &Self) -> Result<(), TribbleException> {
        let mut roots = parent.getTopLevelFeatures();
        // Java copies the parent's current root set before it changes any
        // links. Distinct roots can have become equal since insertion.
        if roots.len() > 1 {
            let mut copy = Vec::with_capacity(roots.len());
            for root in roots {
                if !root.present_in(&copy)? {
                    copy.push(root);
                }
            }
            roots = copy;
        }
        let derives = self.derives_from();
        if !derives.is_empty() {
            let mut selected = Vec::new();
            for root in roots {
                if root.id_in(derives) {
                    selected.push(root);
                } else {
                    let descendants = root.tryGetDescendents()?;
                    let found = descendants.iter().any(|f| f.id_in(derives));
                    if found {
                        selected.push(root);
                    }
                }
            }
            roots = selected;
        }
        let graph = self.join(parent);
        let child = self.key;
        let p = parent.key;
        if !Self::has_link(&graph, child, |n| &n.parents, p)? {
            graph
                .borrow_mut()
                .nodes
                .get_mut(&child)
                .unwrap()
                .parents
                .push(p);
        }
        if !Self::has_link(&graph, p, |n| &n.children, child)? {
            graph
                .borrow_mut()
                .nodes
                .get_mut(&p)
                .unwrap()
                .children
                .push(child);
        }
        // A child first inherits the new roots through its entire subtree.
        // Removal of the old root starts only once that operation succeeds.
        // Java inserts both links before propagating roots. A cycle
        // aborts that operation with the earlier changes still visible.
        // Track the active path only. Shared subtrees are not cycles.
        let mut active = Vec::new();
        let mut work = vec![(child, None, 0)];
        while let Some((key, remove, depth)) = work.pop() {
            if let Some(old) = remove {
                let g = graph.borrow();
                let mut matched = None;
                for (i, &id) in g.nodes[&key].roots.iter().enumerate() {
                    if Self::same_node(&graph, &g, id, old)? {
                        matched = Some(i);
                        break;
                    }
                }
                drop(g);
                if let Some(index) = matched {
                    graph
                        .borrow_mut()
                        .nodes
                        .get_mut(&key)
                        .unwrap()
                        .roots
                        .remove(index);
                }
            } else {
                if !graph.borrow().nodes[&key].children.is_empty() {
                    active.truncate(depth);
                    if active.contains(&key) {
                        return Err(Self::recursion_error());
                    }
                    active.push(key);
                }
                for root in &roots {
                    if !Self::has_link(&graph, key, |n| &n.roots, root.key)? {
                        graph
                            .borrow_mut()
                            .nodes
                            .get_mut(&key)
                            .unwrap()
                            .roots
                            .push(root.key);
                    }
                }
            }
            for &next in graph.borrow().nodes[&key].children.iter().rev() {
                work.push((next, Some(remove.unwrap_or(key)), depth + 1));
                if remove.is_none() {
                    work.push((next, None, depth + 1));
                }
            }
        }
        Ok(())
    }

    pub fn addCoFeature(&self, other: &Self) -> Result<(), TribbleException> {
        let parents = self.getParents();
        let others = other.getParents();
        let mut same = parents.len() == others.len();
        if same {
            for parent in others {
                if !parent.present_in(&parents)? {
                    same = false;
                    break;
                }
            }
        }
        if !same {
            return Err(TribbleException::new(format!(
                "Co-features {} do not have same parents",
                self.getID().unwrap_or("null")
            )));
        }
        for partner in self.getCoFeatures() {
            partner.add_co_shallow(other)?;
            other.add_co_shallow(&partner)?;
        }
        self.add_co_shallow(other)?;
        other.add_co_shallow(self)
    }
    fn add_co_shallow(&self, other: &Self) -> Result<(), TribbleException> {
        let graph = self.join(other);
        if !Self::has_link(&graph, self.key, |n| &n.co_features, other.key)? {
            graph
                .borrow_mut()
                .nodes
                .get_mut(&self.key)
                .unwrap()
                .co_features
                .push(other.key);
        }
        if other.getID().is_none() {
            return Err(TribbleException::new(
                r#"Cannot invoke "String.equals(Object)" because the return value of "htsjdk.tribble.gff.Gff3FeatureImpl.getID()" is null"#,
            ));
        }
        if other.getID() != self.getID() {
            return Err(TribbleException::new(format!(
                "Attempting to add co-feature with id {} to feature with id {}",
                other.getID().unwrap_or("null"),
                self.getID().unwrap_or("null")
            )));
        }
        Ok(())
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        Some(self) == other.into()
    }
    pub fn hashCode(&self) -> i32 {
        self.data.hashCode()
    }
}

impl Locatable for Gff3FeatureImpl {
    fn getContig(&self) -> Option<&str> {
        self.data.getContig()
    }
    fn getStart(&self) -> i32 {
        self.data.getStart()
    }
    fn getEnd(&self) -> i32 {
        self.data.getEnd()
    }
}
impl Feature for Gff3FeatureImpl {}

impl Gff3Feature for Gff3FeatureImpl {
    type Related = Self;
    fn getBaseData(&self) -> &Gff3BaseData {
        &self.data
    }
    fn getTopLevelFeatures(&self) -> Vec<Self> {
        let roots = self.linked(|n| &n.roots);
        if roots.is_empty() {
            vec![self.clone()]
        } else {
            roots
        }
    }
    fn isTopLevelFeature(&self) -> bool {
        self.component().borrow().nodes[&self.key].roots.is_empty()
    }
    fn getParents(&self) -> Vec<Self> {
        self.linked(|n| &n.parents)
    }
    fn getChildren(&self) -> Vec<Self> {
        self.linked(|n| &n.children)
    }
    fn getCoFeatures(&self) -> Vec<Self> {
        self.linked(|n| &n.co_features)
    }
    fn hasParents(&self) -> bool {
        !self.component().borrow().nodes[&self.key]
            .parents
            .is_empty()
    }
    fn hasChildren(&self) -> bool {
        !self.component().borrow().nodes[&self.key]
            .children
            .is_empty()
    }
    fn hasCoFeatures(&self) -> bool {
        !self.component().borrow().nodes[&self.key]
            .co_features
            .is_empty()
    }

    fn getAncestors(&self) -> Vec<Self> {
        self.collect_ancestors(false).unwrap_or_default()
    }
    fn getDescendents(&self) -> Vec<Self> {
        self.collect_descendants().unwrap_or_default()
    }
    fn flatten(&self) -> Vec<Self> {
        let mut result = vec![self.clone()];
        result.extend(self.getDescendents());
        result
    }
}

#[derive(Default)]
struct Snapshot {
    nodes: HashSet<Data>,
    parents: HashSet<(Data, Data)>,
    children: HashSet<(Data, Data)>,
    co_features: Vec<HashSet<Data>>,
}
impl Snapshot {
    fn of(feature: &Gff3FeatureImpl) -> Self {
        let mut s = Self::default();
        for root in feature.getTopLevelFeatures() {
            for f in root.flatten() {
                s.nodes.insert(f.data.clone());
                for p in f.getParents() {
                    s.parents.insert((f.data.clone(), p.data));
                }
                for c in f.getChildren() {
                    s.children.insert((f.data.clone(), c.data));
                }
                if f.hasCoFeatures() {
                    let mut group: HashSet<_> =
                        f.getCoFeatures().into_iter().map(|c| c.data).collect();
                    group.insert(f.data.clone());
                    if !s.co_features.contains(&group) {
                        s.co_features.push(group);
                    }
                }
            }
        }
        s
    }
}
impl PartialEq for Gff3FeatureImpl {
    fn eq(&self, other: &Self) -> bool {
        if self.key == other.key {
            return true;
        }
        if self.data != other.data {
            return false;
        }
        let a = Snapshot::of(self);
        let b = Snapshot::of(other);
        a.nodes == b.nodes
            && a.parents == b.parents
            && a.children == b.children
            && a.co_features.len() == b.co_features.len()
            && a.co_features.iter().all(|g| b.co_features.contains(g))
    }
}
impl Eq for Gff3FeatureImpl {}
impl Hash for Gff3FeatureImpl {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.data.hash(state);
    }
}
impl fmt::Debug for Gff3FeatureImpl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gff3FeatureImpl")
            .field("data", &self.data)
            .finish_non_exhaustive()
    }
}
