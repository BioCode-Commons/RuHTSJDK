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
        let derives = self.derives_from();
        if !derives.is_empty() {
            roots.retain(|root| {
                root.id_in(derives) || root.getDescendents().iter().any(|f| f.id_in(derives))
            });
        }
        let graph = self.join(parent);
        let mut g = graph.borrow_mut();
        // Invalid cyclic input would cause unbounded recursion in the Java
        // root propagation routine. Reject it before modifying any links.
        let mut stack = vec![parent.key];
        let mut visited = HashSet::new();
        while let Some(key) = stack.pop() {
            if key == self.key {
                return Err(TribbleException::new("Cyclic GFF3 parent relationship"));
            }
            if visited.insert(key) {
                stack.extend(g.nodes[&key].parents.iter().copied());
            }
        }
        let child = self.key;
        let p = parent.key;
        if !g.nodes[&child]
            .parents
            .iter()
            .any(|id| g.nodes[id].data == parent.data)
        {
            g.nodes.get_mut(&child).unwrap().parents.push(p);
        }
        if !g.nodes[&p]
            .children
            .iter()
            .any(|id| g.nodes[id].data == self.data)
        {
            g.nodes.get_mut(&p).unwrap().children.push(child);
        }
        let mut work = vec![(child, Vec::new())];
        while let Some((key, mut former_roots)) = work.pop() {
            let node = g.nodes.get_mut(&key).unwrap();
            for root in &roots {
                if !node.roots.contains(&root.key) {
                    node.roots.push(root.key);
                }
            }
            node.roots.retain(|id| !former_roots.contains(id));
            former_roots.push(key);
            for &next in &node.children {
                work.push((next, former_roots.clone()));
            }
        }
        Ok(())
    }

    pub fn addCoFeature(&self, other: &Self) -> Result<(), TribbleException> {
        let parents = self.getParents();
        let others = other.getParents();
        if parents.len() != others.len() || !parents.iter().all(|p| others.contains(p)) {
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
        let mut g = graph.borrow_mut();
        if !g.nodes[&self.key]
            .co_features
            .iter()
            .any(|id| g.nodes[id].data == other.data)
        {
            g.nodes
                .get_mut(&self.key)
                .unwrap()
                .co_features
                .push(other.key);
        }
        if other.getID() != self.getID() || other.getID().is_none() {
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
        // Resolve each parent's ancestry first so Derives_from can select
        // the matching branch without changing the direct parent set.
        let mut resolved: HashMap<u64, Vec<Self>> = HashMap::new();
        let mut work = vec![(self.clone(), false)];
        while let Some((node, ready)) = work.pop() {
            if resolved.contains_key(&node.key) {
                continue;
            }
            let parents = node.getParents();
            if !ready {
                work.push((node, true));
                work.extend(parents.into_iter().map(|p| (p, false)));
                continue;
            }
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
            let mut seen = HashSet::new();
            ancestors.retain(|p| seen.insert(p.key));
            resolved.insert(node.key, ancestors);
        }
        resolved.remove(&self.key).unwrap_or_default()
    }

    fn getDescendents(&self) -> Vec<Self> {
        let mut result = Vec::new();
        let mut seen = HashSet::new();
        let mut work = vec![(self.clone(), None::<Rc<HashSet<String>>>)];
        while let Some((node, path)) = work.pop() {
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
                    work.push((child, Some(lineage.clone())));
                }
            }
        }
        result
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
    // The cell in a record only delays its hash, whose value never changes.
    #[allow(clippy::mutable_key_type)]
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
