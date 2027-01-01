/*
 * Copyright (c) 2012 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! A VCF header keeps original declaration order independently of the
//! first-wins indexes used for field, filter, and contig lookups.
#![allow(non_snake_case, non_camel_case_types, non_upper_case_globals)]
use super::{
    VCFAltHeaderLine, VCFConstants, VCFContigHeaderLine, VCFFilterHeaderLine, VCFFormatHeaderLine,
    VCFHeaderLine, VCFHeaderLineCount, VCFHeaderLineError as Error, VCFHeaderLineType,
    VCFHeaderVersion as Version, VCFIDHeaderLine, VCFInfoHeaderLine, VCFMetaHeaderLine,
    VCFPedigreeHeaderLine, VCFSampleHeaderLine, VCFSimpleHeaderLine,
};
use crate::htsjdk::{
    beta::plugin::HtsHeader,
    samtools::{util::JavaComparable, SAMSequenceDictionary},
    tribble::TribbleException,
    variant::variantcontext::VariantContextComparator,
};
use std::{
    collections::{hash_map::Entry, HashMap},
    fmt,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HEADER_FIELDS {
    CHROM,
    POS,
    ID,
    REF,
    ALT,
    QUAL,
    FILTER,
    INFO,
}
impl HEADER_FIELDS {
    pub const fn values() -> [Self; 8] {
        [
            Self::CHROM,
            Self::POS,
            Self::ID,
            Self::REF,
            Self::ALT,
            Self::QUAL,
            Self::FILTER,
            Self::INFO,
        ]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::CHROM => "CHROM",
            Self::POS => "POS",
            Self::ID => "ID",
            Self::REF => "REF",
            Self::ALT => "ALT",
            Self::QUAL => "QUAL",
            Self::FILTER => "FILTER",
            Self::INFO => "INFO",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|k| k.name() == name)
            .ok_or_else(|| {
                format!("No enum constant htsjdk.variant.vcf.VCFHeader.HEADER_FIELDS.{name}")
            })
    }
}
impl fmt::Display for HEADER_FIELDS {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

// Rust needs an explicit carrier for the heterogeneous Java VCFHeaderLine
// collection. Each variant retains the concrete class for equality, formatting,
// and type-specific indexing. Unknown keys can use Plain or Simple.
macro_rules! metadata {
    ($($variant:ident($ty:ident)),+ $(,)?)=>{
        #[derive(Debug,Clone,PartialEq,Eq)]
        pub enum VCFMetadataLine { $($variant($ty)),+ }
        $(impl From<$ty> for VCFMetadataLine {
            fn from(line:$ty)->Self{Self::$variant(line)}
        })+
        impl VCFMetadataLine {
            fn base(&self)->&VCFHeaderLine {
                match self {$(Self::$variant(line)=>line),+}
            }
            pub fn hashCode(&self)->i32 {
                match self {$(Self::$variant(line)=>line.hashCode()),+}
            }
            pub(crate) fn shouldBeAddedToDictionary(&self)->bool {
                match self {$(Self::$variant(line)=>line.shouldBeAddedToDictionary()),+}
            }
        }
    };
}
metadata! {
    Plain(VCFHeaderLine),Simple(VCFSimpleHeaderLine),Info(VCFInfoHeaderLine),
    Format(VCFFormatHeaderLine),Filter(VCFFilterHeaderLine),Contig(VCFContigHeaderLine),
    Alt(VCFAltHeaderLine),Sample(VCFSampleHeaderLine),Pedigree(VCFPedigreeHeaderLine),Meta(VCFMetaHeaderLine),
}
impl VCFMetadataLine {
    pub fn getKey(&self) -> &str {
        self.base().getKey()
    }
    pub fn getValue(&self) -> Option<&str> {
        self.base().getValue()
    }
    pub(crate) fn asIDHeaderLine(&self) -> Option<&dyn VCFIDHeaderLine> {
        Some(match self {
            Self::Plain(_) => return None,
            Self::Simple(x) => x,
            Self::Info(x) => x,
            Self::Format(x) => x,
            Self::Filter(x) => x,
            Self::Contig(x) => x,
            Self::Alt(x) => x,
            Self::Sample(x) => x,
            Self::Pedigree(x) => x,
            Self::Meta(x) => x,
        })
    }
    pub fn getID(&self) -> Option<&str> {
        self.asIDHeaderLine().map(|l| l.getID())
    }
    pub fn toString(&self) -> Result<String, Error> {
        match self {
            Self::Plain(x) => Ok(x.toString()),
            Self::Info(x) => Ok(x.toString()),
            Self::Format(x) => Ok(x.toString()),
            Self::Simple(x) => x.toString(),
            Self::Filter(x) => x.toString(),
            Self::Contig(x) => x.toString(),
            Self::Alt(x) => x.toString(),
            Self::Sample(x) => x.toString(),
            Self::Pedigree(x) => x.toString(),
            Self::Meta(x) => x.toString(),
        }
    }
    pub fn compareTo(&self, other: &Self) -> Result<i32, Error> {
        match (self, other) {
            (Self::Contig(a), Self::Contig(b)) => Ok(a.compareTo(b)),
            _ => Ok(self.toString()?.javaCompareTo(&other.toString()?)),
        }
    }
    fn lookup_key(&self) -> (Group, &str) {
        match self {
            Self::Info(x) => (Group::Info, x.getID()),
            Self::Format(x) => (Group::Format, x.getID()),
            Self::Filter(x) => (Group::Filter, x.getID()),
            Self::Contig(x) => (Group::Contig, x.getID()),
            _ => (Group::Other, self.getKey()),
        }
    }
    // LinkedHashSet tests the stored hash before equals. Source and Version
    // affect the compound hash, though not the equality test.
    pub(super) fn sameSetEntry(&self, other: &Self) -> bool {
        self == other && self.hashCode() == other.hashCode()
    }
}
impl fmt::Display for VCFMetadataLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.toString() {
            Ok(s) => f.write_str(&s),
            Err(e) => fmt::Display::fmt(&e, f),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Group {
    Info,
    Format,
    Filter,
    Contig,
    Other,
}
#[derive(Debug, Clone, Default)]
struct Lookup {
    by_name: HashMap<String, usize>,
    in_order: Vec<usize>,
}
impl Lookup {
    fn add(&mut self, key: &str, index: usize) -> bool {
        if let Entry::Vacant(slot) = self.by_name.entry(key.to_owned()) {
            slot.insert(index);
            self.in_order.push(index);
            true
        } else {
            false
        }
    }
}

/// A header owns its declarations. Its borrowed accessors cannot invalidate
/// indexes by changing a declaration behind the header's back. Use copy for
/// the upstream copy constructor or Clone to preserve the version and flags.
#[derive(Debug, Clone)]
pub struct VCFHeader {
    version: Option<Version>,
    lines: Vec<VCFMetadataLine>,
    indexes: HashMap<Group, Lookup>,
    samples: Vec<String>,
    sorted: bool,
    ordered: Option<Vec<String>>,
    offsets: Option<HashMap<String, i32>>,
    write_engine: bool,
    write_command: bool,
}

// Two typed contigs compare by index. All other pairs compare by their
// encoded text. A plain "contig" line can therefore make the comparison
// non-transitive. In that case the search path in Java's TreeSet decides
// both order and duplicate suppression. Reproduce its red-black insertion
// using indices into the original rows. Index zero is the black leaf.
fn mixed_contig_order<T>(rows: &[T], compare: impl Fn(&T, &T) -> std::cmp::Ordering) -> Vec<usize> {
    #[derive(Clone, Default)]
    struct Node {
        parent: usize,
        child: [usize; 2],
        red: bool,
    }
    fn rotate(nodes: &mut [Node], root: &mut usize, old: usize, side: usize) {
        let new = nodes[old].child[side];
        let middle = nodes[new].child[1 - side];
        nodes[old].child[side] = middle;
        if middle != 0 {
            nodes[middle].parent = old;
        }
        let parent = nodes[old].parent;
        nodes[new].parent = parent;
        if parent == 0 {
            *root = new;
        } else {
            let edge = usize::from(nodes[parent].child[1] == old);
            nodes[parent].child[edge] = new;
        }
        nodes[new].child[1 - side] = old;
        nodes[old].parent = new;
    }
    let mut tree = vec![Node::default(); rows.len() + 1];
    let mut root = 0;
    'insert: for (i, row) in rows.iter().enumerate() {
        let mut x = i + 1;
        if root == 0 {
            root = x;
            continue;
        }
        let mut at = root;
        loop {
            let order = compare(row, &rows[at - 1]);
            if order.is_eq() {
                continue 'insert;
            }
            let edge = usize::from(order.is_gt());
            let next = tree[at].child[edge];
            if next == 0 {
                tree[at].child[edge] = x;
                tree[x].parent = at;
                tree[x].red = true;
                break;
            }
            at = next;
        }
        while tree[tree[x].parent].red {
            let parent = tree[x].parent;
            let grand = tree[parent].parent;
            let side = usize::from(tree[grand].child[1] == parent);
            let uncle = tree[grand].child[1 - side];
            if tree[uncle].red {
                tree[parent].red = false;
                tree[uncle].red = false;
                tree[grand].red = true;
                x = grand;
            } else {
                let inner = tree[parent].child[1 - side] == x;
                if inner {
                    rotate(&mut tree, &mut root, parent, 1 - side);
                }
                tree[if inner { x } else { parent }].red = false;
                tree[grand].red = true;
                rotate(&mut tree, &mut root, grand, side);
                break;
            }
        }
        tree[root].red = false;
    }
    let mut order = Vec::with_capacity(rows.len());
    let mut stack = Vec::new();
    let mut current = root;
    while current != 0 || !stack.is_empty() {
        while current != 0 {
            stack.push(current);
            current = tree[current].child[0];
        }
        current = stack.pop().expect("non-empty in-order stack");
        order.push(current - 1);
        current = tree[current].child[1];
    }
    order
}

impl HtsHeader for VCFHeader {}
impl Default for VCFHeader {
    fn default() -> Self {
        Self::new()
    }
}
impl VCFHeader {
    pub const serialVersionUID: i64 = 1;
    pub const METADATA_INDICATOR: &'static str = "##";
    pub const HEADER_INDICATOR: &'static str = "#";
    pub const SOURCE_KEY: &'static str = "source";
    pub const REFERENCE_KEY: &'static str = "reference";
    pub const CONTIG_KEY: &'static str = "contig";
    pub const INTERVALS_KEY: &'static str = "intervals";
    pub const EXCLUDE_INTERVALS_KEY: &'static str = "excludeIntervals";
    pub const INTERVAL_MERGING_KEY: &'static str = "interval_merging";
    pub const INTERVAL_SET_RULE_KEY: &'static str = "interval_set_rule";
    pub const INTERVAL_PADDING_KEY: &'static str = "interval_padding";
    pub fn new() -> Self {
        Self::fromMetaDataAndSamples([], Vec::new()).expect("empty samples are unique")
    }
    /// The metadata-only overload leaves the optional sample maps absent.
    pub fn fromMetaData(metaData: impl IntoIterator<Item = VCFMetadataLine>) -> Self {
        let mut header = Self {
            version: None,
            lines: Vec::new(),
            indexes: HashMap::new(),
            samples: Vec::new(),
            sorted: true,
            ordered: None,
            offsets: None,
            write_engine: true,
            write_command: true,
        };
        let mut seen: HashMap<i32, Vec<usize>> = HashMap::new();
        for line in metaData {
            if Version::isFormatString(line.getKey()) {
                continue;
            }
            let bucket = seen.entry(line.hashCode()).or_default();
            if bucket.iter().any(|&i| header.lines[i] == line) {
                continue;
            }
            bucket.push(header.lines.len());
            // Unlike addMetaDataLine, the constructor retains distinct lines
            // with repeated lookup keys in the ordered master collection.
            header.register(&line);
            header.lines.push(line);
        }
        header.add_deprecated_partner();
        header
    }
    pub fn fromMetaDataAndSamples(
        metaData: impl IntoIterator<Item = VCFMetadataLine>,
        genotypeSampleNames: Vec<String>,
    ) -> Result<Self, Error> {
        let mut h = Self::fromMetaData(metaData);
        let mut offsets = HashMap::with_capacity(genotypeSampleNames.len());
        let mut ascii = true;
        for (i, name) in genotypeSampleNames.iter().enumerate() {
            ascii &= name.is_ascii();
            if offsets.insert(name.clone(), i as i32).is_some() {
                return Err(TribbleException::invalidHeader(
                    "BUG: VCF header has duplicate sample names",
                )
                .into());
            }
        }
        let mut ordered = genotypeSampleNames.clone();
        // All names are distinct at this point. For ASCII the byte order
        // agrees with Java UTF-16 order, including proper prefixes.
        if ascii {
            ordered.sort_unstable();
        } else {
            ordered.sort_unstable_by(|a, b| a.javaCompareTo(b).cmp(&0));
        }
        h.sorted = ordered == genotypeSampleNames;
        h.ordered = Some(ordered);
        h.offsets = Some(offsets);
        h.samples = genotypeSampleNames;
        Ok(h)
    }
    pub fn withVersion(
        version: impl Into<Option<Version>>,
        metaData: impl IntoIterator<Item = VCFMetadataLine>,
        samples: Vec<String>,
    ) -> Result<Self, Error> {
        let mut h = Self::fromMetaDataAndSamples(metaData, samples)?;
        h.setVCFHeaderVersion(version)?;
        Ok(h)
    }
    pub fn copy(toCopy: &Self) -> Self {
        Self::fromMetaDataAndSamples(toCopy.lines.iter().cloned(), toCopy.samples.clone())
            .expect("source header has unique samples")
    }
    pub fn validateVersionTransition(
        fromVersion: impl Into<Option<Version>>,
        toVersion: impl Into<Option<Version>>,
    ) -> Result<(), Error> {
        let to = toVersion
            .into()
            .ok_or_else(|| Error::IllegalArgument("object cannot be null.".into()))?;
        if let Some(from) = fromVersion.into() {
            // The reverse-direction check in 5.0.0 is exactly VCF4_3.
            if (to >= Version::VCF4_3 && from < Version::VCF4_3)
                || (to < Version::VCF4_3 && from == Version::VCF4_3)
            {
                return Err(TribbleException::new(format!(
                    "VCF cannot be automatically promoted from {from} to {to}"
                ))
                .into());
            }
        }
        Ok(())
    }
    pub fn setVCFHeaderVersion(
        &mut self,
        version: impl Into<Option<Version>>,
    ) -> Result<(), Error> {
        let version = version.into();
        Self::validateVersionTransition(self.version, version)?;
        self.version = version;
        Ok(())
    }
    pub fn getVCFHeaderVersion(&self) -> Option<Version> {
        self.version
    }
    fn register(&mut self, line: &VCFMetadataLine) -> bool {
        let (group, key) = line.lookup_key();
        self.indexes
            .entry(group)
            .or_default()
            .add(key, self.lines.len())
    }
    #[allow(deprecated)]
    fn add_deprecated_partner(&mut self) {
        if self.hasFormatLine(VCFConstants::GENOTYPE_LIKELIHOODS_KEY)
            && !self.hasFormatLine(VCFConstants::GENOTYPE_PL_KEY)
        {
            let pl=VCFFormatHeaderLine::new(VCFConstants::GENOTYPE_PL_KEY,VCFHeaderLineCount::G,VCFHeaderLineType::Integer,
                "Normalized, Phred-scaled likelihoods for genotypes as defined in the VCF specification").expect("valid PL declaration");
            self.addMetaDataLine(pl);
        }
    }
    pub fn addMetaDataLine(&mut self, headerLine: impl Into<VCFMetadataLine>) {
        let line = headerLine.into();
        if self.register(&line) {
            self.lines.push(line);
            self.add_deprecated_partner();
        }
    }
    // Java's merged map holds references to the original declarations.
    // Preserve that visible count mutation without exposing the lookup keys
    // or the master metadata list for mutation.
    pub(super) fn promote_count(&mut self, original: &VCFMetadataLine) {
        match self
            .lines
            .iter_mut()
            .find(|line| line.sameSetEntry(original))
        {
            Some(VCFMetadataLine::Info(line)) => line.setNumberToUnbounded(),
            Some(VCFMetadataLine::Format(line)) => line.setNumberToUnbounded(),
            _ => {}
        }
    }
    fn lookup(&self, group: Group, key: &str) -> Option<&VCFMetadataLine> {
        let &index = self.indexes.get(&group)?.by_name.get(key)?;
        self.lines.get(index)
    }
    fn group(&self, group: Group) -> impl Iterator<Item = &VCFMetadataLine> {
        self.indexes
            .get(&group)
            .into_iter()
            .flat_map(|i| &i.in_order)
            .map(move |&i| &self.lines[i])
    }
    pub fn getContigLines(&self) -> Vec<&VCFContigHeaderLine> {
        self.group(Group::Contig)
            .filter_map(|l| match l {
                VCFMetadataLine::Contig(x) => Some(x),
                _ => None,
            })
            .collect()
    }
    pub fn getSequenceDictionary(&self) -> Result<Option<SAMSequenceDictionary>, Error> {
        let lines = self.getContigLines();
        if lines.is_empty() {
            return Ok(None);
        }
        let records = lines
            .into_iter()
            .map(|l| l.getSAMSequenceRecord())
            .collect::<Result<Vec<_>, _>>()?;
        SAMSequenceDictionary::fromSequences(records)
            .map(Some)
            .map_err(Error::IllegalArgument)
    }
    pub fn setSequenceDictionary(
        &mut self,
        dictionary: &SAMSequenceDictionary,
    ) -> Result<(), Error> {
        self.lines
            .retain(|l| !matches!(l, VCFMetadataLine::Contig(_)));
        self.indexes.clear();
        for (i, line) in self.lines.iter().enumerate() {
            let (g, k) = line.lookup_key();
            self.indexes.entry(g).or_default().add(k, i);
        }
        for record in dictionary.getSequences() {
            self.addMetaDataLine(VCFContigHeaderLine::fromSequenceRecord(
                record,
                record.getAssembly(),
            )?);
        }
        Ok(())
    }
    pub fn getVCFRecordComparator(&self) -> Result<VariantContextComparator, Error> {
        VariantContextComparator::fromHeaderLines(self.getContigLines())
    }
    /// Filter and ID lists scan the full master list, including repeated IDs.
    pub fn getFilterLines(&self) -> Vec<&VCFFilterHeaderLine> {
        self.lines
            .iter()
            .filter_map(|l| match l {
                VCFMetadataLine::Filter(x) => Some(x),
                _ => None,
            })
            .collect()
    }
    pub fn getIDHeaderLines(&self) -> Vec<&dyn VCFIDHeaderLine> {
        self.lines
            .iter()
            .filter_map(VCFMetadataLine::asIDHeaderLine)
            .collect()
    }
    pub fn getHeaderFields(&self) -> [HEADER_FIELDS; 8] {
        HEADER_FIELDS::values()
    }
    fn version_line(&self) -> VCFMetadataLine {
        let v = if self.version >= Some(Version::VCF4_3) {
            Version::VCF4_3
        } else {
            Version::VCF4_2
        };
        VCFHeaderLine::new(v.getFormatString(), v.getVersionString())
            .expect("valid version")
            .into()
    }
    pub fn getMetaDataInInputOrder(&self) -> Vec<VCFMetadataLine> {
        let version = self.version_line();
        let mut result = Vec::with_capacity(self.lines.len() + 1);
        result.push(version.clone());
        result.extend(self.lines.iter().filter(|l| **l != version).cloned());
        result
    }
    /// Sort like TreeSet. Contigs compare by index to each other, all
    /// other comparisons use the encoded text in Java UTF-16 order.
    pub fn getMetaDataInSortedOrder(&self) -> Result<Vec<VCFMetadataLine>, Error> {
        let mut lines = Vec::with_capacity(self.lines.len());
        let mut mixed = false;
        let mut ascii = true;
        for line in &self.lines {
            let encoded = line.toString()?;
            ascii &= encoded.is_ascii();
            mixed |=
                matches!(line, VCFMetadataLine::Contig(_)) != (line.getKey() == Self::CONTIG_KEY);
            lines.push((line, encoded));
        }
        let order = |(a, x): &(&VCFMetadataLine, String), (b, y): &(&VCFMetadataLine, String)| {
            if let (VCFMetadataLine::Contig(a), VCFMetadataLine::Contig(b)) = (a, b) {
                a.getContigIndex().cmp(&b.getContigIndex())
            } else if ascii {
                x.cmp(y)
            } else {
                x.javaCompareTo(y).cmp(&0)
            }
        };
        // A normal header has typed contigs only under the contig key.
        // Keep the ordinary stable sort for that common case.
        if mixed {
            let mut result = vec![self.version_line()];
            for i in mixed_contig_order(&lines, order) {
                if *lines[i].0 != result[0] {
                    result.push(lines[i].0.clone());
                }
            }
            return Ok(result);
        }
        lines.sort_by(order);
        lines.dedup_by(|a, b| order(a, b).is_eq());
        let version = self.version_line();
        let mut result = Vec::with_capacity(lines.len() + 1);
        result.push(version.clone());
        result.extend(
            lines
                .into_iter()
                .filter(|(l, _)| **l != version)
                .map(|(l, _)| l.clone()),
        );
        Ok(result)
    }
    pub fn getMetaDataLine(&self, key: &str) -> Option<&VCFMetadataLine> {
        self.lines.iter().find(|line| line.getKey() == key)
    }
    pub fn getGenotypeSamples(&self) -> &[String] {
        &self.samples
    }
    pub fn getNGenotypeSamples(&self) -> i32 {
        self.samples.len() as i32
    }
    pub fn hasGenotypingData(&self) -> bool {
        !self.samples.is_empty()
    }
    pub fn samplesWereAlreadySorted(&self) -> bool {
        self.sorted
    }
    pub fn getColumnCount(&self) -> i32 {
        let extra = if self.hasGenotypingData() {
            self.getNGenotypeSamples().wrapping_add(1)
        } else {
            0
        };
        (HEADER_FIELDS::values().len() as i32).wrapping_add(extra)
    }
    pub fn getInfoHeaderLines(&self) -> Vec<&VCFInfoHeaderLine> {
        self.group(Group::Info)
            .filter_map(|l| match l {
                VCFMetadataLine::Info(x) => Some(x),
                _ => None,
            })
            .collect()
    }
    pub fn getFormatHeaderLines(&self) -> Vec<&VCFFormatHeaderLine> {
        self.group(Group::Format)
            .filter_map(|l| match l {
                VCFMetadataLine::Format(x) => Some(x),
                _ => None,
            })
            .collect()
    }
    pub fn getInfoHeaderLine(&self, id: &str) -> Option<&VCFInfoHeaderLine> {
        match self.lookup(Group::Info, id)? {
            VCFMetadataLine::Info(x) => Some(x),
            _ => None,
        }
    }
    pub fn getFormatHeaderLine(&self, id: &str) -> Option<&VCFFormatHeaderLine> {
        match self.lookup(Group::Format, id)? {
            VCFMetadataLine::Format(x) => Some(x),
            _ => None,
        }
    }
    pub fn getFilterHeaderLine(&self, id: &str) -> Option<&VCFFilterHeaderLine> {
        match self.lookup(Group::Filter, id)? {
            VCFMetadataLine::Filter(x) => Some(x),
            _ => None,
        }
    }
    pub fn hasInfoLine(&self, id: &str) -> bool {
        self.getInfoHeaderLine(id).is_some()
    }
    pub fn hasFormatLine(&self, id: &str) -> bool {
        self.getFormatHeaderLine(id).is_some()
    }
    pub fn hasFilterLine(&self, id: &str) -> bool {
        self.getFilterHeaderLine(id).is_some()
    }
    pub fn getOtherHeaderLine(&self, key: &str) -> Option<&VCFMetadataLine> {
        self.lookup(Group::Other, key)
    }
    pub fn getOtherHeaderLines(&self) -> Vec<&VCFMetadataLine> {
        self.group(Group::Other).collect()
    }
    pub fn isWriteEngineHeaders(&self) -> bool {
        self.write_engine
    }
    pub fn setWriteEngineHeaders(&mut self, value: bool) {
        self.write_engine = value;
    }
    pub fn isWriteCommandLine(&self) -> bool {
        self.write_command
    }
    pub fn setWriteCommandLine(&mut self, value: bool) {
        self.write_command = value;
    }
    pub fn getSampleNamesInOrder(&self) -> Option<&[String]> {
        self.ordered.as_deref()
    }
    pub fn getSampleNameToOffset(&self) -> Option<&HashMap<String, i32>> {
        self.offsets.as_ref()
    }
    pub fn toString(&self) -> Result<String, Error> {
        let mut result = String::from("[VCFHeader:");
        for line in &self.lines {
            result.push_str("\n\t");
            result.push_str(&line.toString()?);
        }
        result.push_str("\n]");
        Ok(result)
    }
}
impl fmt::Display for VCFHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.toString() {
            Ok(s) => f.write_str(&s),
            Err(e) => fmt::Display::fmt(&e, f),
        }
    }
}
