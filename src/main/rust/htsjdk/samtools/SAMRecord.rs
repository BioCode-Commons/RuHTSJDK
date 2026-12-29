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

//! In-memory SAM records, including validation, read and mate coordinates,
//! flags, CIGAR, SAM text, reversal and auxiliary attributes.
//!
//! The independent SAMRecordAttributes API is also available on a SAMRecord
//! via Deref. Java null and empty sequences remain distinct. Fallible methods
//! preserve exception classes and messages as structured errors.
//! Shallow copies share read buffers, array tags and any existing transient
//! cache. Deep copies own independent buffers and start without a cache.
#![allow(non_snake_case)]

use super::{
    binary_tag_codec::{encode as encode_tag, ScalarTags},
    DecodedTag, SAMBinaryTagAndUnsignedArrayValue, SAMBinaryTagAndValue as Node, SAMTag,
    SAMTagArray, SAMTagValue as Value, TextTagCodec,
};
use std::fmt;

#[path = "PackedRecords.rs"]
mod packed_records;
pub(crate) use packed_records::PackedCigar;
pub use packed_records::{PackedRecords, RecordUnpacker};

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum SAMAttributeError {
    IllegalArgument(String),
    Runtime(String),
    Sam(String),
    NullPointer(String),
    Index(String),
    /// Failure while decoding an auxiliary field from a retained BAM block, or in a script.
    Binary {
        class_name: &'static str,
        message: Option<String>,
    },
}
impl SAMAttributeError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::Runtime(_) => "java.lang.RuntimeException",
            Self::Sam(_) => "htsjdk.samtools.SAMException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::Index(_) => "java.lang.ArrayIndexOutOfBoundsException",
            Self::Binary { class_name, .. } => class_name,
        }
    }
    pub fn getMessage(&self) -> &str {
        match self {
            Self::IllegalArgument(s)
            | Self::Runtime(s)
            | Self::Sam(s)
            | Self::NullPointer(s)
            | Self::Index(s) => s,
            Self::Binary { message, .. } => message.as_deref().unwrap_or_default(),
        }
    }
    pub fn getMessageOrNull(&self) -> Option<&str> {
        match self {
            Self::Binary { message, .. } => message.as_deref(),
            _ => Some(self.getMessage()),
        }
    }
}
impl std::error::Error for SAMAttributeError {}
impl fmt::Display for SAMAttributeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
use SAMAttributeError as Error;

/// Accept a standard tag, a two-code-unit tag name or the packed short.
pub trait SAMAttributeKey {
    fn binaryTag(&self) -> Result<i16, Error>;
    fn tagName(&self) -> Result<&str, Error>;
}
impl SAMAttributeKey for str {
    fn binaryTag(&self) -> Result<i16, Error> {
        SAMTag::makeBinaryTag(self).map_err(Error::IllegalArgument)
    }
    fn tagName(&self) -> Result<&str, Error> {
        Ok(self)
    }
}
impl SAMAttributeKey for String {
    fn binaryTag(&self) -> Result<i16, Error> {
        self.as_str().binaryTag()
    }
    fn tagName(&self) -> Result<&str, Error> {
        Ok(self.as_str())
    }
}
impl<T: SAMAttributeKey + ?Sized> SAMAttributeKey for &T {
    fn binaryTag(&self) -> Result<i16, Error> {
        T::binaryTag(*self)
    }
    fn tagName(&self) -> Result<&str, Error> {
        T::tagName(*self)
    }
}
impl SAMAttributeKey for SAMTag {
    fn binaryTag(&self) -> Result<i16, Error> {
        Ok(self.getBinaryTag())
    }
    fn tagName(&self) -> Result<&str, Error> {
        Ok(self.name())
    }
}
impl SAMAttributeKey for i16 {
    fn binaryTag(&self) -> Result<i16, Error> {
        Ok(*self)
    }
    fn tagName(&self) -> Result<&str, Error> {
        SAMTag::makeStringTag(*self).map_err(Error::Index)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SAMTagAndValue {
    pub tag: String,
    pub value: Value,
}
impl SAMTagAndValue {
    pub fn new(tag: impl Into<String>, value: impl Into<Value>) -> Self {
        Self {
            tag: tag.into(),
            value: value.into(),
        }
    }
}

// A shallow record clone shares the immutable variable bytes. If a clone
// precedes the first attribute access, it gets an independent decoder. Once
// decoded, the ordinary Node clone keeps the existing array sharing rules.
#[derive(Clone, Debug)]
struct DeferredTags {
    original: Arc<BAMVariableData>,
    offset: i32,
    /// The bytes are those that a writer makes of the list of the tags.
    canonical: bool,
    /// The STRICT reader that made the index has looked the read group up in the header.
    validated: bool,
    policy: ValidationStringency,
    scalars: OnceLock<Option<Box<ScalarTags>>>,
    decoded: OnceLock<Result<Option<Node>, Error>>,
    reported: OnceLock<()>,
    callback: OnceLock<()>,
}
impl DeferredTags {
    // Once checked, a scalar block is logically decoded even if no node
    // was requested. This matters for clearAttributes and signedness.
    fn pending(&self) -> bool {
        self.decoded.get().is_none() && self.scalars.get().is_none()
    }

    fn packed(&self) -> Option<(&ScalarTags, &[u8])> {
        if self.decoded.get().is_some() {
            return None;
        }
        self.indexed()
    }

    fn indexed(&self) -> Option<(&ScalarTags, &[u8])> {
        let bytes = self
            .original
            .bytes
            .get(usize::try_from(self.offset).ok()?..)?;
        Some((self.scalars.get()?.as_ref()?, bytes))
    }

    /// Tags as a writer has put them out, without the rest of a BAM record. They count as
    /// read, so that none of the rules for a block that nobody has read applies, nor the
    /// one for CG.
    fn encoded(bytes: Vec<u8>, index: ScalarTags, policy: ValidationStringency) -> Self {
        Self {
            original: Arc::new(BAMVariableData {
                attributes_size: bytes.len() as i32,
                bytes,
                name_size: 0,
                bases_offset: 0,
                read_length: 0,
            }),
            offset: 0,
            canonical: true,
            validated: false,
            policy,
            scalars: OnceLock::from(Some(Box::new(index))),
            decoded: OnceLock::new(),
            reported: OnceLock::new(),
            callback: OnceLock::from(()),
        }
    }

    /// Change tags that `encoded` has got, unless a clone shares them.
    fn replace(&mut self, tag: i16, field: &[u8]) -> bool {
        if !self.canonical {
            return false;
        }
        let Some(data) = Arc::get_mut(&mut self.original) else {
            return false;
        };
        let Some(Some(index)) = self.scalars.get_mut() else {
            return false;
        };
        if !index.replace(&mut data.bytes, tag, field) {
            return false;
        }
        data.attributes_size = data.bytes.len() as i32;
        self.decoded = OnceLock::new();
        true
    }

    fn checkScalars(&self) -> bool {
        if self.decoded.get().is_some() {
            return false;
        }
        self.scalars
            .get_or_init(|| {
                let bytes = self
                    .original
                    .bytes
                    .get(usize::try_from(self.offset).ok()?..)?;
                ScalarTags::skim(bytes).map(Box::new)
            })
            .is_some()
    }

    fn decode(&self) -> &Result<Option<Node>, Error> {
        self.decoded.get_or_init(|| {
            let bytes = &self.original.bytes;
            let length = (bytes.len() as i32).wrapping_sub(self.offset);
            super::BinaryTagCodec::readTags(bytes, self.offset, length, self.policy).map_err(|e| {
                Error::Binary {
                    class_name: e.className(),
                    message: e.getMessage(),
                }
            })
        })
    }
}
// A shallow SAMRecord clone has independent tag nodes but shares array
// values. Delay the linked-list copy while callers only read field values.
// The protected node getters must also expose distinct, stable identities.
#[derive(Debug)]
struct TagList {
    nodes: Arc<Node>,
    copy: Option<OnceLock<Box<Node>>>,
}
impl Clone for TagList {
    fn clone(&self) -> Self {
        Self {
            nodes: self.nodes.clone(),
            copy: Some(OnceLock::new()),
        }
    }
}
impl TagList {
    fn new(head: Node) -> Self {
        Self {
            nodes: Arc::new(head),
            copy: None,
        }
    }
    fn exposed(&self) -> &Node {
        match &self.copy {
            Some(view) => view.get_or_init(|| Box::new(self.nodes.copy())),
            None => &self.nodes,
        }
    }
    fn edits(&mut self) -> &mut Node {
        if let Some(view) = self.copy.take().and_then(OnceLock::into_inner) {
            self.nodes = Arc::from(view);
        }
        Arc::make_mut(&mut self.nodes)
    }
    fn into_head(self) -> Node {
        match self.copy.and_then(OnceLock::into_inner) {
            Some(view) => *view,
            None => Arc::unwrap_or_clone(self.nodes),
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct SAMRecordAttributes {
    attributes: Option<TagList>,
    deferred: Option<Box<DeferredTags>>,
    // The CIGAR can consume a CG tag supplied either on disk or by a
    // setter. Some(None) means CG was the only tag.
    without_cg: OnceLock<Option<Box<Node>>>,
}
impl PartialEq for SAMRecordAttributes {
    fn eq(&self, other: &Self) -> bool {
        self.decoded() == other.decoded()
    }
}
impl Eq for SAMRecordAttributes {}
macro_rules! integer_getter {
    ($name:ident,$type:ty,$range:literal) => {
        pub fn $name(&self, key: impl SAMAttributeKey) -> Result<Option<$type>, Error> {
            let Some(value) = self.getAttribute(&key)? else {
                return Ok(None);
            };
            let n = match number(value) {
                Some(n) => n,
                None => {
                    return Err(Error::Runtime(format!(
                        "Value for tag {} is not Number: class {}",
                        key.tagName()?,
                        value.className()
                    )))
                }
            };
            match <$type>::try_from(n) {
                Ok(n) => Ok(Some(n)),
                Err(_) => Err(Error::Runtime(format!(
                    "Value for tag {} is not in {} range: {n}",
                    key.tagName()?,
                    $range
                ))),
            }
        }
    };
}
macro_rules! array_getter {
    ($name:ident,$kind:ident,$item:ty,$expected:literal,$sign:expr) => {
        pub fn $name(
            &self,
            key: impl SAMAttributeKey,
        ) -> Result<Option<&SAMTagArray<$item>>, Error> {
            let Some(node) = self.find(&key)? else {
                return Ok(None);
            };
            let Value::$kind(array) = node.value() else {
                return Err(wrong_type(key.tagName()?, node.value(), $expected));
            };
            if let Some(unsigned) = $sign {
                if node.isUnsignedArray() != unsigned {
                    let sign = if unsigned { "unsigned" } else { "signed" };
                    return Err(Error::Sam(format!(
                        "Value for tag {} is not {sign}",
                        key.tagName()?
                    )));
                }
            }
            Ok(Some(array))
        }
    };
}

fn number(v: &Value) -> Option<i64> {
    if let Value::Float(n) = v {
        Some(*n as i64)
    } else {
        v.asInteger()
    }
}
fn wrong_type(tag: &str, v: &Value, expected: &str) -> Error {
    Error::Sam(format!(
        "Value for tag {tag} is not a {expected}: class {}",
        v.className()
    ))
}

impl SAMRecordAttributes {
    pub const fn new() -> Self {
        Self {
            attributes: None,
            deferred: None,
            without_cg: OnceLock::new(),
        }
    }
    pub fn fromBinaryAttributes(attributes: Option<Node>) -> Self {
        Self {
            attributes: attributes.map(TagList::new),
            deferred: None,
            without_cg: OnceLock::new(),
        }
    }
    pub fn setAttributes(&mut self, attributes: Option<Node>) {
        self.attributes = attributes.map(TagList::new);
        self.deferred = None;
        self.without_cg.take();
    }

    fn decoded(&self) -> Result<Option<&Node>, &Error> {
        if let Some(list) = self.without_cg.get() {
            return Ok(list.as_deref());
        }
        self.originalTags()
    }
    fn originalTags(&self) -> Result<Option<&Node>, &Error> {
        match &self.deferred {
            None => Ok(self.attributes.as_ref().map(|list| list.nodes.as_ref())),
            Some(tags) => match tags.decode() {
                Ok(nodes) => Ok(nodes.as_ref()),
                Err(_) if tags.reported.get().is_some() => Ok(None),
                Err(e) => Err(e),
            },
        }
    }

    /// Checked form of the protected BAM getter. HTSJDK marks the attributes
    /// decoded before parsing them. After the first failure, later access
    /// observes the previously empty attribute list.
    pub fn tryGetBinaryAttributes(&self) -> Result<Option<&Node>, Error> {
        if self.deferred.is_none() && self.without_cg.get().is_none() {
            return Ok(self.attributes.as_ref().map(TagList::exposed));
        }
        self.checkedTags()
    }
    fn checkedTags(&self) -> Result<Option<&Node>, Error> {
        if let Some(list) = self.without_cg.get() {
            return Ok(list.as_deref());
        }
        self.tryOriginalTags()
    }
    fn tryOriginalTags(&self) -> Result<Option<&Node>, Error> {
        match self.originalTags() {
            Ok(nodes) => Ok(nodes),
            Err(error) => {
                let tags = self.deferred.as_ref().expect("deferred attribute error");
                if tags.reported.set(()).is_ok() {
                    Err(error.clone())
                } else {
                    Ok(None)
                }
            }
        }
    }

    /// Legacy optional view. Missing or undecodable attributes have no
    /// binary list. A pending error remains observable by the next checked
    /// getter, including getAttribute and getAttributes.
    pub fn getBinaryAttributes(&self) -> Option<&Node> {
        if self.deferred.is_none() && self.without_cg.get().is_none() {
            return self.attributes.as_ref().map(TagList::exposed);
        }
        self.decoded().ok().flatten()
    }
    fn materialize(&mut self) -> Result<(), Error> {
        if let Some(list) = self.without_cg.take() {
            self.attributes = list.map(|n| TagList::new(*n));
            self.deferred = None;
            return Ok(());
        }
        if self.deferred.is_some() {
            self.tryGetBinaryAttributes()?;
            if let Some(tags) = self.deferred.take() {
                // The only unsuccessful decode reaching this branch was
                // already reported by a previous checked getter.
                self.attributes = match tags.decoded.into_inner() {
                    Some(Ok(nodes)) => nodes.map(TagList::new),
                    Some(Err(_)) => None,
                    None => unreachable!("checked getter initialized the tag cache"),
                };
            }
        }
        Ok(())
    }
    pub fn tryIntoBinaryAttributes(mut self) -> Result<Option<Node>, Error> {
        self.materialize()?;
        Ok(self.attributes.map(TagList::into_head))
    }
    /// Legacy option-only form. Use tryIntoBinaryAttributes when the source
    /// may contain malformed binary data.
    pub fn intoBinaryAttributes(self) -> Option<Node> {
        self.tryIntoBinaryAttributes().ok().flatten()
    }
    pub fn clearAttributes(&mut self) {
        self.setAttributes(None);
    }
    pub fn getAttributesBinarySize(&self) -> i32 {
        -1
    }
    pub fn getAttributes(&self) -> Result<Vec<SAMTagAndValue>, Error> {
        self.tryGetBinaryAttributes()?
            .into_iter()
            .flat_map(Node::iter)
            .map(|node| {
                let key = SAMTag::makeStringTag(node.tag()).map_err(Error::Index)?;
                Ok(SAMTagAndValue::new(key, node.value().clone()))
            })
            .collect()
    }
    pub fn deepCopy(&self) -> Self {
        match self.decoded() {
            Ok(nodes) => Self::fromBinaryAttributes(nodes.map(Node::deepCopy)),
            // Preserve an unreported failure in the infallible copy API.
            Err(_) => self.clone(),
        }
    }
    fn find(&self, key: impl SAMAttributeKey) -> Result<Option<&Node>, Error> {
        let tag = key.binaryTag()?;
        if let Some((index, bytes)) = self.deferred.as_deref().and_then(DeferredTags::packed) {
            if let Some(hit) = index.find(bytes, tag) {
                return Ok(hit);
            }
        }
        Ok(self.checkedTags()?.and_then(|n| n.find(tag)))
    }
    // Equivalence: EQH-PACKED-TAGS
    pub fn hasAttribute(&self, key: impl SAMAttributeKey) -> Result<bool, Error> {
        let tag = key.binaryTag()?;
        if let Some((index, _)) = self.deferred.as_deref().and_then(DeferredTags::packed) {
            return Ok(index.contains(tag));
        }
        Ok(self.find(tag)?.is_some())
    }
    pub fn getAttribute(&self, key: impl SAMAttributeKey) -> Result<Option<&Value>, Error> {
        Ok(self.find(key)?.map(Node::value))
    }
    pub fn isAllowedAttributeValue(value: &Value) -> bool {
        Node::isAllowedAttributeValue(value)
    }
    /// Passing None removes a tag without changing the rest of the list.
    pub fn setAttribute(
        &mut self,
        key: impl SAMAttributeKey,
        value: impl Into<Option<Value>>,
    ) -> Result<(), Error> {
        self.setAttributeWithSign(key, value.into(), false)
    }
    pub fn setUnsignedArrayAttribute(
        &mut self,
        key: impl SAMAttributeKey,
        value: impl Into<Value>,
    ) -> Result<(), Error> {
        let value = value.into();
        if !matches!(
            value,
            Value::ByteArray(_) | Value::ShortArray(_) | Value::IntArray(_) | Value::FloatArray(_)
        ) {
            return Err(Error::IllegalArgument(format!(
                "Non-array passed to setUnsignedArrayAttribute for tag {}",
                key.tagName()?
            )));
        }
        self.setAttributeWithSign(key, Some(value), true)
    }
    pub fn setAttributeWithSign(
        &mut self,
        key: impl SAMAttributeKey,
        value: Option<Value>,
        unsigned: bool,
    ) -> Result<(), Error> {
        let tag = key.binaryTag()?;
        self.materialize()?;
        let Some(value) = value else {
            self.attributes = self
                .attributes
                .take()
                .and_then(|head| head.into_head().remove(tag))
                .map(TagList::new);
            return Ok(());
        };
        let node = if unsigned {
            SAMBinaryTagAndUnsignedArrayValue::new(tag, value)
                .map_err(Error::IllegalArgument)?
                .intoTag()
        } else {
            Node::new(tag, value).map_err(Error::IllegalArgument)?
        };
        match &mut self.attributes {
            None => self.attributes = Some(TagList::new(node)),
            Some(head) => {
                head.edits()
                    .insert(node)
                    .map_err(|e| Error::Runtime(e.to_owned()))?;
            }
        }
        Ok(())
    }
    pub fn setDecodedTag(&mut self, entry: DecodedTag) -> Result<(), Error> {
        let (key, flagged) = entry.intoParts();
        self.setAttributeWithSign(key, Some(flagged.value), flagged.isUnsignedArray)
    }
    /// Render fields in binary tag order, preserving unsigned array types.
    pub fn textTags(&self) -> Result<Vec<String>, Error> {
        let codec = TextTagCodec::new();
        self.tryGetBinaryAttributes()?
            .into_iter()
            .flat_map(Node::iter)
            .map(|node| {
                let name = SAMTag::makeStringTag(node.tag()).map_err(Error::Index)?;
                if node.isUnsignedArray() {
                    codec.encodeUnsignedArray(name, node.value())
                } else {
                    codec.encode(name, node.value())
                }
                .map_err(Error::IllegalArgument)
            })
            .collect()
    }
    integer_getter!(getIntegerAttribute, i32, "Integer");
    integer_getter!(getShortAttribute, i16, "Short");
    // The upstream Byte getter also mentions Short in its range error.
    integer_getter!(getByteAttribute, i8, "Short");
    pub fn getUnsignedIntegerAttribute(
        &self,
        key: impl SAMAttributeKey,
    ) -> Result<Option<i64>, Error> {
        let tag = key.binaryTag()?;
        let Some(value) = self.getAttribute(tag)? else {
            return Ok(None);
        };
        match number(value){
            Some(n) if u32::try_from(n).is_ok()=>Ok(Some(n)),
            Some(n)=>Err(Error::Sam(format!("Unsigned integer value of tag {} is out of bounds for a 32-bit unsigned integer: {n}",tag.tagName()?))),
            None=>Err(Error::Sam(format!("Unexpected attribute value data type class {} for tag {}",value.className(),tag.tagName()?))),
        }
    }
    pub fn getStringAttribute(&self, key: impl SAMAttributeKey) -> Result<Option<&str>, Error> {
        let tag = key.binaryTag()?;
        if let Some((index, bytes)) = self.deferred.as_deref().and_then(DeferredTags::packed) {
            if let Some(value) = index.string(bytes, tag) {
                return Ok(value);
            }
        }
        match self.getAttribute(tag)? {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(v) => Err(wrong_type(key.tagName()?, v, "String")),
        }
    }
    pub fn getCharacterAttribute(&self, key: impl SAMAttributeKey) -> Result<Option<u16>, Error> {
        match self.getAttribute(&key)? {
            None => Ok(None),
            Some(Value::Character(c)) => Ok(Some(*c)),
            Some(v) => Err(wrong_type(key.tagName()?, v, "Character")),
        }
    }
    pub fn getFloatAttribute(&self, key: impl SAMAttributeKey) -> Result<Option<f32>, Error> {
        match self.getAttribute(&key)? {
            None => Ok(None),
            Some(Value::Float(n)) => Ok(Some(*n)),
            Some(v) => Err(wrong_type(key.tagName()?, v, "Float")),
        }
    }
    pub fn isUnsignedArrayAttribute(&self, key: impl SAMAttributeKey) -> Result<bool, Error> {
        let tag = key.binaryTag()?;
        let Some(head) = self.tryGetBinaryAttributes()? else {
            return Err(Error::NullPointer("Cannot invoke \"htsjdk.samtools.SAMBinaryTagAndValue.find(short)\" because \"this.mAttributes\" is null".to_owned()));
        };
        if let Some(node) = head.find(tag) {
            Ok(node.isUnsignedArray())
        } else {
            Err(Error::Sam(format!(
                "Tag {} is not present in this SAMRecord",
                key.tagName()?
            )))
        }
    }
    array_getter!(getByteArrayAttribute, ByteArray, u8, "byte[]", None::<bool>);
    array_getter!(
        getUnsignedByteArrayAttribute,
        ByteArray,
        u8,
        "byte[]",
        Some(true)
    );
    array_getter!(
        getSignedByteArrayAttribute,
        ByteArray,
        u8,
        "byte[]",
        Some(false)
    );
    array_getter!(
        getUnsignedShortArrayAttribute,
        ShortArray,
        i16,
        "short[]",
        Some(true)
    );
    array_getter!(
        getSignedShortArrayAttribute,
        ShortArray,
        i16,
        "short[]",
        Some(false)
    );
    array_getter!(
        getUnsignedIntArrayAttribute,
        IntArray,
        i32,
        "int[]",
        Some(true)
    );
    array_getter!(
        getSignedIntArrayAttribute,
        IntArray,
        i32,
        "int[]",
        Some(false)
    );
    array_getter!(
        getFloatArrayAttribute,
        FloatArray,
        f32,
        "float[]",
        None::<bool>
    );
}

use super::{
    util::{heap_limit, BinaryCodec, QualityRecord, StringUtil},
    AlignmentBlock, Cigar, GenomicIndexUtil, SAMFileHeader, SAMFileSource, SAMFlag,
    SAMReadGroupRecord, SAMValidationError, SAMValidationErrorType, TextCigarCodec,
    ValidationStringency,
};
use std::{
    any::{Any, TypeId},
    borrow::Cow,
    collections::{HashMap, HashSet},
    hash::Hash,
    ops::{Deref, DerefMut},
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SAMRecordError {
    StringIndex(String),
    NegativeArraySize(String),
    OutOfMemory(String),
    TruncatedCigar,
    IllegalArgument(String),
    IllegalState(String),
    NullPointer(String),
    ClassCast(String),
    Index(String),
    Format(String),
    UnsupportedOperation(String),
    Attribute(SAMAttributeError),
    /// An exception and its cause.
    Caused(Box<(Self, Self)>),
}
impl SAMRecordError {
    /// Fail as Java does when it makes an array for so many bases or qualities. It does so
    /// before it looks whether the record has them.
    pub(super) fn check_array(length: i32) -> RecordResult<()> {
        let size =
            usize::try_from(length).map_err(|_| Self::NegativeArraySize(length.to_string()))?;
        Self::in_heap(heap_limit::check(size))
    }
    /// Fail as Java does when objects of `size` bytes, all needed at once, are more than its heap.
    pub(super) fn check_objects(size: u64) -> RecordResult<()> {
        Self::in_heap(heap_limit::fits(size))
    }
    fn in_heap(result: std::io::Result<()>) -> RecordResult<()> {
        result.map_err(|e| Self::OutOfMemory(BinaryCodec::read_message(&e).unwrap_or_default()))
    }
    pub fn className(&self) -> &'static str {
        match self {
            Self::OutOfMemory(_) => "java.lang.OutOfMemoryError",
            Self::StringIndex(_) => "java.lang.StringIndexOutOfBoundsException",
            Self::NegativeArraySize(_) => "java.lang.NegativeArraySizeException",
            Self::TruncatedCigar => "java.lang.IndexOutOfBoundsException",
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::IllegalState(_) => "java.lang.IllegalStateException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::ClassCast(_) => "java.lang.ClassCastException",
            Self::Index(_) => "java.lang.ArrayIndexOutOfBoundsException",
            Self::Format(_) => "htsjdk.samtools.SAMFormatException",
            Self::UnsupportedOperation(_) => "java.lang.UnsupportedOperationException",
            Self::Attribute(e) => e.className(),
            Self::Caused(e) => e.0.className(),
        }
    }

    pub fn getMessage(&self) -> &str {
        match self {
            Self::TruncatedCigar => "java.lang.IndexOutOfBoundsException",
            Self::StringIndex(s)
            | Self::NegativeArraySize(s)
            | Self::OutOfMemory(s)
            | Self::IllegalArgument(s)
            | Self::IllegalState(s)
            | Self::NullPointer(s)
            | Self::ClassCast(s)
            | Self::Index(s)
            | Self::Format(s)
            | Self::UnsupportedOperation(s) => s,
            Self::Attribute(e) => e.getMessage(),
            Self::Caused(e) => e.0.getMessage(),
        }
    }
    pub fn getMessageOrNull(&self) -> Option<&str> {
        match self {
            Self::TruncatedCigar => None,
            Self::Attribute(error) => error.getMessageOrNull(),
            Self::Caused(error) => error.0.getMessageOrNull(),
            _ => Some(self.getMessage()),
        }
    }
}
impl From<SAMAttributeError> for SAMRecordError {
    fn from(e: SAMAttributeError) -> Self {
        Self::Attribute(e)
    }
}
impl std::error::Error for SAMRecordError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Caused(error) => Some(&error.1),
            _ => None,
        }
    }
}
impl fmt::Display for SAMRecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
type RecordResult<T> = Result<T, SAMRecordError>;
use SAMRecordError as RecordError;

fn encode_phred(data: &[u8]) -> RecordResult<String> {
    data.iter()
        .map(|&q| {
            if q <= 93 {
                Ok(char::from(q + 33))
            } else {
                Err(RecordError::IllegalArgument(format!(
                    "Cannot encode phred score: {q}"
                )))
            }
        })
        .collect()
}

fn decode_phred(text: &str) -> RecordResult<Vec<u8>> {
    // Valid SAM qualities have a one-byte representation. Leave unusual
    // input to the UTF-16 path so it reports the first bad Java code unit.
    if text.bytes().all(|ch| (33..=126).contains(&ch)) {
        return Ok(text.bytes().map(|ch| ch - 33).collect());
    }
    text.encode_utf16()
        .map(|ch| {
            if (33..=126).contains(&ch) {
                Ok((ch - 33) as u8)
            } else {
                // Java reports a single UTF-16 code unit, including an unmatched surrogate.
                let unit = char::from_u32(u32::from(ch)).unwrap_or('?');
                Err(RecordError::IllegalArgument(format!(
                    "Invalid fastq character: {unit}"
                )))
            }
        })
        .collect()
}

/// The distinction between a missing index and an index of -1 affects
/// equality and hashing, including after a lazy lookup of an unknown name.
#[derive(Debug, Clone)]
struct Reference {
    name: Arc<str>,
    index: OnceLock<i32>,
}
impl Default for Reference {
    fn default() -> Self {
        Self {
            name: Arc::clone(Self::unmapped()),
            index: OnceLock::new(),
        }
    }
}
impl Reference {
    // Retain the resolved name when a record is detached from a header.
    // An index alone cannot represent aliases or unresolved names.
    fn unmapped() -> &'static Arc<str> {
        static STAR: OnceLock<Arc<str>> = OnceLock::new();
        STAR.get_or_init(|| Arc::from(SAMRecord::NO_ALIGNMENT_REFERENCE_NAME))
    }
    fn set_index(&mut self, index: Option<i32>) {
        self.index = index.map(OnceLock::from).unwrap_or_default();
    }
    fn index(&self, h: Option<&SAMFileHeader>) -> RecordResult<i32> {
        if let Some(&i) = self.index.get() {
            return Ok(i);
        }
        let i = SAMRecord::resolveIndexFromName(&self.name, h, false)?.unwrap_or(-1);
        Ok(*self.index.get_or_init(|| i))
    }
    fn set_name(&mut self, name: &str, h: Option<&SAMFileHeader>) -> RecordResult<()> {
        let ix = if h.is_some() || name == "*" {
            SAMRecord::resolveIndexFromName(name, h, false)?
        } else {
            None
        };
        let canonical = match ix {
            Some(i) => Arc::clone(SAMRecord::sharedReferenceName(i, h)?),
            None if name == self.name.as_ref() => {
                self.set_index(ix);
                return Ok(());
            }
            None => Arc::from(name),
        };
        self.set_index(ix);
        self.name = canonical;
        Ok(())
    }
}

/// A published version is immutable while another shallow copy can borrow it.
/// This lets a caller keep a byte slice across an edit to a different record
/// without holding a read lock or invalidating that slice.
#[derive(Default)]
pub(crate) struct RecordBytes {
    // Within a present buffer, None denotes the shared zero-length SAM
    // sentinel. Some(empty) is an independently allocated Java byte[0].
    // A null array is represented outside this type by an absent buffer.
    data: Option<Vec<u8>>,
    edits: OnceLock<Box<SharedEdits>>,
}

impl RecordBytes {
    pub(crate) fn new(data: Vec<u8>) -> Arc<Self> {
        if data.is_empty() {
            Arc::default()
        } else {
            Self::from_array(data)
        }
    }

    pub(crate) fn from_array(data: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            data: Some(data),
            edits: OnceLock::new(),
        })
    }

    fn is_sentinel(&self) -> bool {
        // Mutable guards cannot change a buffer's length.
        self.data.is_none()
    }

    #[inline]
    pub(crate) fn current(value: &Self) -> &[u8] {
        match value.edits.get() {
            Some(edits) => edits.snapshot(),
            None => value.data.as_deref().unwrap_or_default(),
        }
    }

    pub(crate) fn edit(owner: &mut Arc<Self>) -> SAMRecordBufferMut<'_> {
        if Arc::strong_count(owner) == 1 {
            // Only the exclusive owner can create another strong reference.
            let bytes = Arc::get_mut(owner).expect("unique record buffer");
            if let Some(edits) = bytes.edits.take() {
                if let Some(data) = &mut bytes.data {
                    *data = edits.live.into_inner().expect("record buffer");
                }
            }
            let data = bytes.data.as_deref_mut().unwrap_or_default();
            return SAMRecordBufferMut(BufferEdit::Exclusive(data));
        }
        let edits = owner.edits.get_or_init(|| {
            Box::new(SharedEdits {
                live: Mutex::new(owner.data.clone().unwrap_or_default()),
                ..Default::default()
            })
        });
        let before = edits.live.lock().expect("record buffer").clone();
        SAMRecordBufferMut(BufferEdit::Shared(&edits.live, before.clone(), before))
    }
}

// A borrowed &[u8] has no release notification. Keep one immutable copy
// per distinct value actually borrowed, even if edits cycle through it.
#[derive(Default)]
struct SharedEdits {
    live: Mutex<Vec<u8>>,
    hashes: std::hash::RandomState,
    snapshots: OnceLock<Box<Snapshot>>,
}

struct Snapshot {
    hash: u64,
    bytes: Box<[u8]>,
    children: [OnceLock<Box<Snapshot>>; 2],
}

impl SharedEdits {
    fn snapshot(&self) -> &[u8] {
        use std::hash::BuildHasher;
        let live = self.live.lock().expect("record buffer");
        // Order by a randomized hash so successive edits in sorted order
        // do not create a linear chain. Check the bytes on a collision.
        let hash = self.hashes.hash_one(&*live);
        let mut slot = &self.snapshots;
        loop {
            let node = slot.get_or_init(|| {
                Box::new(Snapshot {
                    hash,
                    bytes: live.clone().into_boxed_slice(),
                    children: Default::default(),
                })
            });
            match (hash, live.as_slice()).cmp(&(node.hash, &node.bytes)) {
                std::cmp::Ordering::Equal => return &node.bytes,
                std::cmp::Ordering::Less => slot = &node.children[0],
                std::cmp::Ordering::Greater => slot = &node.children[1],
            }
        }
    }
}

impl fmt::Debug for RecordBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(RecordBytes::current(self), f)
    }
}

/// A fixed-length byte array shared with a record's bases, qualities or both.
/// Cloning the handle shares the array. Attaching a different handle to a
/// field detaches that field alone.
///
/// A BAM writer can reuse the original encoded bytes after a direct array
/// edit, just as in HTSJDK. When editing a handle obtained from a decoded
/// record, reattach it with [SAMRecord::setReadBasesBuffer] or
/// [SAMRecord::setBaseQualitiesBuffer] before writing that record to BAM.
#[derive(Clone, Debug)]
pub struct SAMRecordBuffer(Arc<RecordBytes>);

impl SAMRecordBuffer {
    #[inline]
    pub(crate) fn same_array(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Takes ownership of the allocation. An empty vector represents a
    /// distinct zero-length array, as in [SAMRecord::setReadBasesArray].
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(RecordBytes::from_array(bytes))
    }

    /// Reads the latest published bytes. This slice remains a snapshot
    /// if another handle edits the buffer.
    pub fn as_slice(&self) -> &[u8] {
        RecordBytes::current(&self.0)
    }

    /// Drop publishes the bytes that differ from the start of the edit.
    /// Overlapping edits to different bytes merge. The last guard dropped
    /// wins for a byte changed by both.
    pub fn edit(&mut self) -> SAMRecordBufferMut<'_> {
        RecordBytes::edit(&mut self.0)
    }
}

impl From<Vec<u8>> for SAMRecordBuffer {
    fn from(bytes: Vec<u8>) -> Self {
        Self::new(bytes)
    }
}

enum BufferEdit<'a> {
    Exclusive(&'a mut [u8]),
    Shared(&'a Mutex<Vec<u8>>, Vec<u8>, Vec<u8>),
}

/// Mutable access to a record's bases or qualities. Drop this guard to make
/// the edited bytes visible to shallow clones and [SAMRecordBuffer] handles.
/// An unshared buffer is edited directly.
pub struct SAMRecordBufferMut<'a>(BufferEdit<'a>);

impl Deref for SAMRecordBufferMut<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match &self.0 {
            BufferEdit::Exclusive(data) => data,
            BufferEdit::Shared(_, data, _) => data,
        }
    }
}
impl DerefMut for SAMRecordBufferMut<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        match &mut self.0 {
            BufferEdit::Exclusive(data) => data,
            BufferEdit::Shared(_, data, _) => data,
        }
    }
}
impl Drop for SAMRecordBufferMut<'_> {
    fn drop(&mut self) {
        if let BufferEdit::Shared(live, data, before) = &self.0 {
            let mut live = live.lock().expect("record buffer");
            for ((byte, new), old) in live.iter_mut().zip(data).zip(before) {
                if new != old {
                    *byte = *new;
                }
            }
        }
    }
}

/// The runtime type of a materialized alignment can still be BAMRecord in
/// Java. Preserve its reusable variable block independently of decoded tags.
#[derive(Clone, Debug)]
struct BAMVariableData {
    bytes: Vec<u8>,
    attributes_size: i32,
    name_size: i16,
    bases_offset: i32,
    read_length: i32,
}

impl BAMVariableData {
    // Offsets describe the original BAM layout, even after a setter
    // changes the length of the decoded name, CIGAR or sequence.
    fn name(&self) -> Option<String> {
        self.name_bytes().map(StringUtil::bytesToString)
    }
    fn name_bytes(&self) -> Option<&[u8]> {
        let n = usize::try_from(self.name_size).ok()?.checked_sub(1)?;
        self.bytes.get(..n)
    }

    fn bases(&self) -> Option<Arc<RecordBytes>> {
        let length = usize::try_from(self.read_length).ok()?;
        if length == 0 {
            return Some(Arc::default());
        }
        let offset = usize::try_from(self.bases_offset).ok()?;
        let packed = self.bytes.get(offset..)?.get(..length.div_ceil(2))?;
        Some(RecordBytes::new(super::SAMUtils::unpackBases(
            packed, length,
        )))
    }

    fn qualities(&self) -> Option<Arc<RecordBytes>> {
        let length = usize::try_from(self.read_length).ok()?;
        if length == 0 {
            return Some(Arc::default());
        }
        let offset = usize::try_from(self.bases_offset)
            .ok()?
            .checked_add(length.div_ceil(2))?;
        let values = self.bytes.get(offset..)?.get(..length)?;
        if values[0] == 0xff {
            Some(Arc::default())
        } else {
            Some(RecordBytes::new(values.to_vec()))
        }
    }
}

// A missing field is decoded on the first getter, not on the setter.
// A clone taken before that getter receives an independent empty cache.
// A later clone shares the decoded arrays just like other shallow copies.
#[derive(Clone, Debug, Default)]
struct RecoveredFields {
    name: OnceLock<Option<String>>,
    bases: OnceLock<Option<Arc<RecordBytes>>>,
    qualities: OnceLock<Option<Arc<RecordBytes>>>,
}

// One validated replacement in the caller's per-pair staging buffer.
// The offsets in the name, CIGAR, sequence and qualities are unchanged.
pub(super) struct MateTags<'a> {
    offset: usize,
    bytes: &'a [u8],
}

#[derive(Clone, Debug)]
struct RetainedBAM {
    original: Arc<BAMVariableData>,
    name_length_valid: bool,
    stale: bool,
    // Tags were changed in the bytes. Java would have marked them stale.
    edited: bool,
    recovered: Option<Box<RecoveredFields>>,
    // eagerDecode takes &self. Keep its state local to this shallow clone.
    eager: OnceLock<()>,
}

// Equivalence: EQH-TAG-EDITS
/// A single final BAM pass with an immutable replacement program. Cache
/// only the last successful bounded tag edit. Each alignment must still
/// pass the independent prefix, bounds and unique-owner checks.
#[doc(hidden)]
pub struct BAMProgramEditor<'p> {
    program: &'p str,
    input: Vec<u8>,
    output: Vec<u8>,
    length: Option<i32>,
    group: Option<std::ops::Range<usize>>,
}

impl<'p> BAMProgramEditor<'p> {
    pub fn new(program: &'p str) -> Self {
        Self {
            program,
            input: Vec::new(),
            output: Vec::new(),
            length: None,
            group: None,
        }
    }

    fn prepare(&mut self, tags: &[u8], length: i32) -> Option<()> {
        if self.length == Some(length) && self.input == tags {
            return Some(());
        }
        // The normalizer may return early after partially writing output.
        // Invalidate the previous hit before the first scratch modification.
        self.length = None;
        self.output.clear();
        self.group =
            SAMRecord::stage_final_program_tags(tags, length, self.program, &mut self.output)?;
        self.input.clear();
        self.input.extend_from_slice(tags);
        self.length = Some(length);
        Some(())
    }

    pub fn stage<'a>(&'a mut self, record: &mut SAMRecord) -> Option<Option<&'a str>> {
        let (raw, offset) = record.checked_program_prefix(self.program)?;
        self.prepare(raw.bytes.get(offset..)?, raw.read_length)?;
        record.commit_bam_program(offset, &self.output, self.group.clone())
    }
}

/// An in-memory SAM alignment. Each record shares the immutable header and
/// the input source. In-place edits affect existing shallow clones. Assigning
/// a new buffer detaches that field without changing the other clones.
/// Tag-array handles retain the sharing semantics of SAMRecordAttributes.
#[derive(Clone, Debug)]
pub struct SAMRecord {
    header: Option<Arc<SAMFileHeader>>,
    // Names and cached CIGAR text are replaced as a whole. Boxed strings
    // keep the same borrowed views without spare capacity in each record.
    name: Option<Box<str>>,
    bases: Option<Arc<RecordBytes>>,
    qualities: Option<Arc<RecordBytes>>,
    reference: Reference,
    start: i32,
    mapq: i32,
    cigar_text: OnceLock<Box<str>>,
    cigar: OnceLock<Cigar>,
    blocks: OnceLock<Vec<AlignmentBlock>>,
    flags: i32,
    mate: Reference,
    mate_start: i32,
    insert_size: i32,
    attributes: SAMRecordAttributes,
    retained_bam: Option<RetainedBAM>,
    // Eager decoding discards the variable bytes, not mReadLengthValid.
    bam_read_length: Option<i32>,
    // This count remains valid after CG replacement and eager decoding.
    bam_cigar_count: Option<i32>,
    stringency: ValidationStringency,
    source: Option<Arc<SAMFileSource>>,
    transient: OnceLock<Arc<TransientCache>>,
}

impl Deref for SAMRecord {
    type Target = SAMRecordAttributes;
    fn deref(&self) -> &Self::Target {
        &self.attributes
    }
}
impl DerefMut for SAMRecord {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // A mutable attribute-list reference can replace the entire list.
        self.invalidate_bam();
        &mut self.attributes
    }
}
impl crate::htsjdk::beta::plugin::HtsRecord for SAMRecord {}
impl QualityRecord for SAMRecord {
    fn getReadBases(&self) -> &[u8] {
        self.getReadBases().unwrap_or_default()
    }
    fn getBaseQualities(&self) -> &[u8] {
        self.getBaseQualities().unwrap_or_default()
    }
}
impl Default for SAMRecord {
    fn default() -> Self {
        Self::new(None)
    }
}

macro_rules! flag {
    ($get:ident, $set:ident, $bit:ident) => {
        pub fn $get(&self) -> bool {
            SAMFlag::$bit.isSet(self.flags)
        }
        pub fn $set(&mut self, value: bool) {
            self.setFlag(value, SAMFlag::$bit);
        }
    };
    (paired $get:ident, $set:ident, $bit:ident) => {
        pub fn $get(&self) -> RecordResult<bool> {
            if !self.getReadPairedFlag() {
                return Err(RecordError::IllegalState(
                    "Inappropriate call if not paired read".into(),
                ));
            }
            Ok(SAMFlag::$bit.isSet(self.flags))
        }
        pub fn $set(&mut self, value: bool) {
            self.setFlag(value, SAMFlag::$bit);
        }
    };
}

// Keep the standalone tag API while giving record-level accessors the
// BAMRecord hook which resolves a CG tag before returning the tag list.
macro_rules! record_tag_getters {
    ($($method:ident => $ty:ty),+ $(,)?) => {$(
        pub fn $method(&self, key: impl SAMAttributeKey) -> Result<$ty, Error> {
            if self.attributes.deferred.is_some() {
                key.binaryTag()?;
                self.prepareLookup()?;
            }
            self.attributes.$method(key)
        }
    )+};
}

impl SAMRecord {
    #[allow(non_upper_case_globals)]
    pub const serialVersionUID: i64 = 1;
    pub const UNKNOWN_MAPPING_QUALITY: i32 = 255;
    pub const NO_MAPPING_QUALITY: i32 = 0;
    pub const NO_ALIGNMENT_REFERENCE_NAME: &'static str = "*";
    pub const NO_ALIGNMENT_REFERENCE_INDEX: i32 = -1;
    pub const NO_ALIGNMENT_CIGAR: &'static str = "*";
    pub const NO_ALIGNMENT_START: i32 = GenomicIndexUtil::UNSET_GENOMIC_LOCATION;
    pub const NULL_SEQUENCE: &'static [u8] = &[];
    pub const NULL_SEQUENCE_STRING: &'static str = "*";
    pub const NULL_QUALS: &'static [u8] = &[];
    pub const NULL_QUALS_STRING: &'static str = "*";
    pub const MAX_INSERT_SIZE: i32 = i32::MAX;
    pub const TAGS_TO_REVERSE_COMPLEMENT: &'static [&'static str] = &["E2", "SQ"];
    pub const TAGS_TO_REVERSE: &'static [&'static str] = &["OQ", "U2"];

    pub fn new(header: impl Into<Option<Arc<SAMFileHeader>>>) -> Self {
        Self::with_initial_fields(
            header.into(),
            Reference::default(),
            Reference::default(),
            Some(Arc::default()),
            Some(Arc::default()),
            OnceLock::from(Box::<str>::from(Self::NO_ALIGNMENT_CIGAR)),
        )
    }

    // Equivalence: EQH-TEXT-FIELDS
    // Only used by the built-in SAM line parser. Every successful parse
    // assigns CIGAR, sequence and qualities, including their "*" values.
    // User factories must still observe a fully initialized record.
    pub(super) fn for_text_line(header: Arc<SAMFileHeader>) -> Self {
        Self::with_initial_fields(
            Some(header),
            Reference::default(),
            Reference::default(),
            None,
            None,
            OnceLock::new(),
        )
    }

    /// Resolve both indices in the same order as the public setters. The
    /// variable BAM block owns the sequence, qualities, and CIGAR until
    /// they are first requested. No placeholder buffers are necessary.
    pub(super) fn for_bam(
        header: Option<Arc<SAMFileHeader>>,
        reference_index: i32,
        mate_index: i32,
    ) -> RecordResult<Box<Self>> {
        Self::from_indices(header, reference_index, mate_index).map(Box::new)
    }

    // Equivalence: EQH-BAM-METRIC-BATCH, EQH-SPARSE-BAM
    /// `for_bam` with the header and the names of `last`, a record of the same file that is no
    /// longer needed. All records share them. Threads that count their owners for each record
    /// wait for each other, most of all if they use different caches.
    pub(super) fn for_bam_after(
        last: Option<Box<Self>>,
        header: &Arc<SAMFileHeader>,
        reference_index: i32,
        mate_index: i32,
    ) -> RecordResult<Box<Self>> {
        let (mut last, mut names) = match last {
            Some(last) => (
                last.header,
                [Some(last.reference.name), Some(last.mate.name)],
            ),
            None => (None, [None, None]),
        };
        let mut resolve = |index| -> RecordResult<Reference> {
            let name = Self::sharedReferenceName(index, Some(header))?;
            let mut names = names.iter_mut();
            let same = names.find_map(|last| last.take_if(|last| Arc::ptr_eq(last, name)));
            Ok(Reference {
                name: same.unwrap_or_else(|| Arc::clone(name)),
                index: OnceLock::from(index),
            })
        };
        let reference = resolve(reference_index)?;
        let mate = resolve(mate_index)?;
        let same = last.take_if(|last| Arc::ptr_eq(last, header));
        Ok(Box::new(Self::with_initial_fields(
            Some(same.unwrap_or_else(|| Arc::clone(header))),
            reference,
            mate,
            None,
            None,
            OnceLock::new(),
        )))
    }

    // Equivalence: EQH-CRAM-AHEAD
    /// Resolve the two names in setter order without allocating placeholders
    /// for buffers that the decoder will supply.
    pub(super) fn from_indices(
        header: Option<Arc<SAMFileHeader>>,
        reference_index: i32,
        mate_index: i32,
    ) -> RecordResult<Self> {
        let resolve = |index| -> RecordResult<Reference> {
            Ok(Reference {
                name: Arc::clone(Self::sharedReferenceName(index, header.as_deref())?),
                index: OnceLock::from(index),
            })
        };
        let reference = resolve(reference_index)?;
        let mate = resolve(mate_index)?;
        Ok(Self::with_initial_fields(
            header,
            reference,
            mate,
            None,
            None,
            OnceLock::new(),
        ))
    }

    /// A supplementary alignment shares read data, but starts with an
    /// independent source, tag list, mate state, and transient cache.
    pub(super) fn newAlignmentForSameRead(&self) -> Self {
        let mut record = Self::with_initial_fields(
            self.header.clone(),
            Reference::default(),
            Reference::default(),
            self.base_buffer().cloned(),
            self.qualityBuffer(),
            OnceLock::from(Box::<str>::from(Self::NO_ALIGNMENT_CIGAR)),
        );
        record.name = self.getReadName().map(Box::from);
        record
    }

    fn with_initial_fields(
        header: Option<Arc<SAMFileHeader>>,
        reference: Reference,
        mate: Reference,
        bases: Option<Arc<RecordBytes>>,
        qualities: Option<Arc<RecordBytes>>,
        cigar_text: OnceLock<Box<str>>,
    ) -> Self {
        Self {
            header,
            name: None,
            bases,
            qualities,
            reference,
            start: Self::NO_ALIGNMENT_START,
            mapq: Self::NO_MAPPING_QUALITY,
            cigar_text,
            cigar: OnceLock::new(),
            blocks: OnceLock::new(),
            flags: 0,
            mate,
            mate_start: 0,
            insert_size: 0,
            attributes: SAMRecordAttributes::new(),
            retained_bam: None,
            bam_read_length: None,
            bam_cigar_count: None,
            stringency: ValidationStringency::SILENT,
            source: None,
            transient: OnceLock::new(),
        }
    }

    fn pendingBAM(&self) -> Option<&BAMVariableData> {
        self.retained_bam
            .as_ref()
            .filter(|raw| raw.eager.get().is_none())
            .map(|raw| raw.original.as_ref())
    }

    /// The optional getters retain their original signatures. Checked access
    /// distinguishes absent SAM data from a damaged deferred BAM field.
    // In line like `tryGetReadBases`.
    #[inline]
    pub fn tryGetReadName(&self) -> RecordResult<Option<&str>> {
        match self.getReadName() {
            None => self.no_name(),
            name => Ok(name),
        }
    }
    #[cold]
    fn no_name(&self) -> RecordResult<Option<&str>> {
        self.pendingBAM().map_or(Ok(None), |raw| {
            Err(RecordError::StringIndex(format!(
                "offset 0, count {}, length {}",
                i32::from(raw.name_size) - 1,
                raw.bytes.len()
            )))
        })
    }

    /// The error of `tryGetReadName`. A name that can be read is not decoded for it.
    #[inline]
    pub fn checkReadName(&self) -> RecordResult<()> {
        if self.name.is_none()
            && self
                .pendingBAM()
                .is_some_and(|raw| raw.name_bytes().is_none())
        {
            self.tryGetReadName()?;
        }
        Ok(())
    }

    // Sorting an unchanged BAM row does not need an owned name. For ASCII
    // the raw bytes compare exactly as the decoded Java string. Keep the
    // normal getter authoritative for edits, malformed and cached fields.
    pub(super) fn ascii_sort_name(&self) -> Option<&[u8]> {
        self.pending_ascii_name().or_else(|| {
            self.getReadName()
                .map(str::as_bytes)
                .filter(|s| s.is_ascii())
        })
    }

    // A tag-only edit marks the whole wire block stale for direct output,
    // but its original name is still authoritative. setReadName separately
    // clears name_length_valid, including when the caller supplies null.
    pub(super) fn pending_ascii_name(&self) -> Option<&[u8]> {
        let raw = self.retained_bam.as_ref()?;
        if self.name.is_some()
            || !raw.name_length_valid
            || raw.eager.get().is_some()
            || raw.recovered.as_ref()?.name.get().is_some()
        {
            return None;
        }
        let size = usize::try_from(raw.original.name_size).ok()?;
        let name = raw.original.bytes.get(..size)?.strip_suffix(&[0])?;
        name.is_ascii().then_some(name)
    }

    /// Borrow an unmodified, uncached ASCII name during a private BAM pass.
    /// A miss leaves the ordinary read-name getter responsible for decoding.
    #[doc(hidden)]
    pub fn pending_bam_ascii_name(&self) -> Option<&str> {
        std::str::from_utf8(self.pending_ascii_name()?).ok()
    }

    /// Private single-pass callers that only need the sign of the file-order
    /// comparison may avoid allocating two Strings. No name is cached on a
    /// miss, so the ordinary comparator still handles null and non-ASCII names.
    pub fn compare_pending_bam_names(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.pending_ascii_name()?.cmp(other.pending_ascii_name()?))
    }

    pub fn getReadName(&self) -> Option<&str> {
        self.name.as_deref().or_else(|| {
            let raw = self.retained_bam.as_ref()?;
            raw.recovered
                .as_ref()?
                .name
                .get_or_init(|| {
                    if raw.eager.get().is_none() {
                        raw.original.name()
                    } else {
                        None
                    }
                })
                .as_deref()
        })
    }
    pub fn setReadName<'a>(&mut self, name: impl Into<Option<&'a str>>) {
        let value = name.into();
        if let Some(cache) = self.reset_bam_field(value.is_none()) {
            cache.name.take();
        }
        if let Some(raw) = &mut self.retained_bam {
            raw.name_length_valid = false;
        }
        self.name = value.map(Box::from);
    }
    pub fn getReadNameLength(&self) -> RecordResult<i32> {
        if let Some(raw) = self.retained_bam.as_ref().filter(|b| b.name_length_valid) {
            return Ok(i32::from(raw.original.name_size) - 1);
        }
        // SAMRecord.getReadNameLength reads the field directly. It does
        // not trigger BAMRecord's lazy read-name getter after a null setter.
        self.name
            .as_deref()
            .or_else(|| {
                self.retained_bam
                    .as_ref()?
                    .recovered
                    .as_ref()?
                    .name
                    .get()?
                    .as_deref()
            })
            .map(|s| if s.is_ascii() { s.len() } else { s.encode_utf16().count() } as i32)
            .ok_or_else(|| {
                RecordError::NullPointer(
                    "Cannot invoke \"String.length()\" because \"this.mReadName\" is null".into(),
                )
            })
    }
    pub fn getPairedReadName(&self) -> String {
        let mut text = self.getReadName().unwrap_or("null").to_owned();
        if self.getReadPairedFlag() {
            text.push_str(if SAMFlag::FIRST_OF_PAIR.isSet(self.flags) {
                " 1/2"
            } else {
                " 2/2"
            });
        }
        text
    }
    pub(crate) fn qualityBuffer(&self) -> Option<Arc<RecordBytes>> {
        self.quality_buffer().cloned()
    }

    pub(crate) fn setSharedBuffers(
        &mut self,
        bases: Arc<RecordBytes>,
        qualities: Arc<RecordBytes>,
    ) {
        self.invalidate_bam();
        self.bam_read_length = None;
        self.bases = Some(bases);
        self.qualities = Some(qualities);
    }

    fn base_buffer(&self) -> Option<&Arc<RecordBytes>> {
        self.bases.as_ref().or_else(|| {
            let raw = self.retained_bam.as_ref()?;
            raw.recovered
                .as_ref()?
                .bases
                .get_or_init(|| {
                    if raw.eager.get().is_none() {
                        raw.original.bases()
                    } else {
                        None
                    }
                })
                .as_ref()
        })
    }
    // In line for the programs that ask it for each record: as a call it made
    // QualityScoreDistribution 3 % slower. The error is in a function of its own.
    #[inline]
    pub fn tryGetReadBases(&self) -> RecordResult<Option<&[u8]>> {
        match self.getReadBases() {
            None => self.no_bases(),
            bases => Ok(bases),
        }
    }
    #[cold]
    fn no_bases(&self) -> RecordResult<Option<&[u8]>> {
        let Some(raw) = self.pendingBAM() else {
            return Ok(None);
        };
        RecordError::check_array(raw.read_length)?;
        let bad = (raw.bases_offset as usize).max(raw.bytes.len());
        Err(RecordError::Index(format!(
            "Index {bad} out of bounds for length {}",
            raw.bytes.len()
        )))
    }

    pub fn getReadBases(&self) -> Option<&[u8]> {
        self.base_buffer().map(|v| RecordBytes::current(v))
    }
    /// Returns a shared handle to the read bases, including edits made
    /// through other handles. A null array has no handle.
    pub fn getReadBasesBuffer(&self) -> Option<SAMRecordBuffer> {
        self.base_buffer().cloned().map(SAMRecordBuffer)
    }
    pub fn getReadBasesMut(&mut self) -> Option<SAMRecordBufferMut<'_>> {
        if self.bases.is_none() {
            self.bases = self.base_buffer().cloned();
            if let Some(cache) = self.retained_bam.as_mut()?.recovered.as_mut() {
                cache.bases.take();
            }
        }
        self.bases.as_mut().map(RecordBytes::edit)
    }
    /// Test the identity of the missing-sequence sentinel. A null array
    /// and a separately allocated empty array both return false.
    pub fn isNullSequenceSentinel(&self) -> bool {
        self.base_buffer().is_some_and(|v| v.is_sentinel())
    }
    /// An empty vector represents NULL_SEQUENCE. Use setReadBasesArray
    /// for a separately allocated zero-length array.
    pub fn setReadBases(&mut self, value: impl Into<Option<Vec<u8>>>) {
        self.replace_bases(value.into().map(RecordBytes::new));
    }
    pub fn setReadBasesArray(&mut self, value: impl Into<Option<Vec<u8>>>) {
        self.replace_bases(value.into().map(RecordBytes::from_array));
    }
    /// Attaches the read bases without copying them. Pass a clone to
    /// keep a handle. Passing `None` is equivalent to `setReadBasesArray(None)`.
    pub fn setReadBasesBuffer(&mut self, value: impl Into<Option<SAMRecordBuffer>>) {
        self.replace_bases(value.into().map(|buffer| buffer.0));
    }
    fn replace_bases(&mut self, value: Option<Arc<RecordBytes>>) {
        if let Some(cache) = self.reset_bam_field(value.is_none()) {
            cache.bases.take();
        }
        self.bam_read_length = None;
        self.bases = value;
    }
    pub fn getReadLength(&self) -> i32 {
        if let Some(length) = self.bam_read_length {
            return length;
        }
        self.getReadBases().map_or(0, |s| s.len() as i32)
    }
    pub fn getReadString(&self) -> RecordResult<String> {
        match self.tryGetReadBases()? {
            None => Err(RecordError::NullPointer(
                "Cannot read the array length because \"readBases\" is null".into(),
            )),
            Some([]) => Ok(Self::NULL_SEQUENCE_STRING.into()),
            Some(seq) => Ok(StringUtil::bytesToString(seq)),
        }
    }
    pub fn setReadString<'a>(&mut self, value: impl Into<Option<&'a str>>) {
        let value = value.into();
        // The Java sentinel assignment bypasses BAMRecord.setReadBases.
        if value == Some(Self::NULL_SEQUENCE_STRING) {
            self.bases = Some(Arc::default());
            return;
        }
        self.setReadBasesArray(value.map(|s| {
            let mut bases = StringUtil::stringToBytes(s);
            for b in &mut bases {
                *b = if *b == b'.' {
                    b'N'
                } else {
                    b.to_ascii_uppercase()
                };
            }
            bases
        }));
    }
    fn quality_buffer(&self) -> Option<&Arc<RecordBytes>> {
        self.qualities.as_ref().or_else(|| {
            let raw = self.retained_bam.as_ref()?;
            raw.recovered
                .as_ref()?
                .qualities
                .get_or_init(|| {
                    if raw.eager.get().is_none() {
                        raw.original.qualities()
                    } else {
                        None
                    }
                })
                .as_ref()
        })
    }
    // In line for the same reason as `tryGetReadBases`.
    #[inline]
    pub fn tryGetBaseQualities(&self) -> RecordResult<Option<&[u8]>> {
        match self.getBaseQualities() {
            None => self.no_qualities(),
            qualities => Ok(qualities),
        }
    }
    #[cold]
    fn no_qualities(&self) -> RecordResult<Option<&[u8]>> {
        let Some(raw) = self.pendingBAM() else {
            return Ok(None);
        };
        RecordError::check_array(raw.read_length)?;
        let end = raw
            .bases_offset
            .wrapping_add(raw.read_length.wrapping_add(1) / 2)
            .wrapping_add(raw.read_length);
        Err(RecordError::Index(format!(
            "arraycopy: last source index {end} out of bounds for byte[{}]",
            raw.bytes.len()
        )))
    }

    pub fn getBaseQualities(&self) -> Option<&[u8]> {
        self.quality_buffer().map(|v| RecordBytes::current(v))
    }
    /// Returns a shared handle to the base qualities, including edits made
    /// through other handles. A null array has no handle.
    pub fn getBaseQualitiesBuffer(&self) -> Option<SAMRecordBuffer> {
        self.quality_buffer().cloned().map(SAMRecordBuffer)
    }
    pub fn getBaseQualitiesMut(&mut self) -> Option<SAMRecordBufferMut<'_>> {
        if self.qualities.is_none() {
            self.qualities = self.quality_buffer().cloned();
            if let Some(cache) = self.retained_bam.as_mut()?.recovered.as_mut() {
                cache.qualities.take();
            }
        }
        self.qualities.as_mut().map(RecordBytes::edit)
    }
    /// Test the identity of the missing-qualities sentinel. A null array
    /// and a separately allocated empty array both return false.
    pub fn isNullQualitiesSentinel(&self) -> bool {
        self.quality_buffer().is_some_and(|v| v.is_sentinel())
    }
    /// An empty vector represents NULL_QUALS. Use setBaseQualitiesArray
    /// for a separately allocated zero-length array.
    pub fn setBaseQualities(&mut self, value: impl Into<Option<Vec<u8>>>) {
        self.replace_qualities(value.into().map(RecordBytes::new));
    }
    pub fn setBaseQualitiesArray(&mut self, value: impl Into<Option<Vec<u8>>>) {
        self.replace_qualities(value.into().map(RecordBytes::from_array));
    }
    /// Attaches the base qualities without copying them. Pass a clone to
    /// keep a handle. Passing `None` is equivalent to `setBaseQualitiesArray(None)`.
    pub fn setBaseQualitiesBuffer(&mut self, value: impl Into<Option<SAMRecordBuffer>>) {
        self.replace_qualities(value.into().map(|buffer| buffer.0));
    }
    fn replace_qualities(&mut self, value: Option<Arc<RecordBytes>>) {
        if let Some(cache) = self.reset_bam_field(value.is_none()) {
            cache.qualities.take();
        }
        self.qualities = value;
    }
    pub fn setBaseQualityString<'a>(
        &mut self,
        value: impl Into<Option<&'a str>>,
    ) -> RecordResult<()> {
        match value.into() {
            Some(Self::NULL_QUALS_STRING) => self.setBaseQualities(Vec::new()),
            text => self.setBaseQualitiesArray(text.map(decode_phred).transpose()?),
        }
        Ok(())
    }
    pub fn getBaseQualityString(&self) -> RecordResult<Option<String>> {
        match self.tryGetBaseQualities()? {
            None => Ok(None),
            Some([]) => Ok(Some(Self::NULL_QUALS_STRING.into())),
            Some(q) => encode_phred(q).map(Some),
        }
    }
    /// `(String) getAttribute(tag)`. Unlike `getStringAttribute`, another type is a
    /// ClassCastException.
    pub fn castString(&self, tag: SAMTag) -> RecordResult<Option<&str>> {
        if let Some(tags) = self.attributes.deferred.as_deref() {
            self.prepareLookup()?;
            if let Some((index, bytes)) = tags.packed() {
                if let Some(text) = index.string(bytes, tag.getBinaryTag()) {
                    return Ok(text);
                }
            }
        }
        match self.attributes.getAttribute(tag)? {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(v) => {
                let class = v.className();
                Err(RecordError::ClassCast(format!("class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')")))
            }
        }
    }
    pub fn getOriginalBaseQualities(&self) -> RecordResult<Option<Vec<u8>>> {
        self.castString(SAMTag::OQ)?
            .filter(|s| !s.is_empty())
            .map(decode_phred)
            .transpose()
    }
    pub fn setOriginalBaseQualities(&mut self, qualities: Option<&[u8]>) -> RecordResult<()> {
        let oq = qualities.map(encode_phred).transpose()?.map(Value::String);
        self.setAttribute(SAMTag::OQ, oq)?;
        Ok(())
    }
    /// Prepare the variable BAM block for immediate output after inserting
    /// missing string tags. Return false without edits if any input field
    /// needs normal decoding. A None value asserts the tag is absent.
    pub fn try_insert_bam_strings_for_output(&mut self, edits: &[(i16, Option<&str>)]) -> bool {
        self.try_insert_bam_strings_with_buffer(edits, &mut Vec::new())
    }

    // Equivalence: EQH-TAG-EDITS
    /// Reuse a caller-owned tag buffer for a sequence of output records.
    /// Validate all edits before touching the retained BAM or its aliases.
    pub fn try_insert_bam_strings_with_buffer(
        &mut self,
        edits: &[(i16, Option<&str>)],
        scratch: &mut Vec<u8>,
    ) -> bool {
        let Some(offset) = self.updated_output_bytes(edits, scratch) else {
            return false;
        };
        self.replace_output_bytes(scratch, offset)
    }

    /// Stage an absent RG in canonical BAM order on an otherwise pristine
    /// output record. Never mutate the record on a failed shape check.
    pub fn try_insert_bam_read_group(&mut self, group: &str, scratch: &mut Vec<u8>) -> bool {
        self.try_insert_unordered_bam_strings(&[(i16::from_le_bytes(*b"RG"), group)], scratch)
    }

    /// Optional borrowed view of mate quality, mate CIGAR and alignment count.
    /// An outer None requires the regular getters. An inner None means absent.
    pub fn pending_alignment_fields(&self) -> Option<(Option<i32>, Option<&str>, Option<i32>)> {
        super::BinaryTagCodec::alignment_fields(self.encoded_view()?)
    }

    /// Prove that all requested binary tag keys are absent on an untouched
    /// BAM record without decoding the tag list. A false result is inconclusive.
    /// Callers must keep the ordinary getters and their original access order.
    /// Use this instead of getters only on a final read-only pass. Later
    /// shallow clones share arrays only when tags were already decoded.
    pub fn pending_bam_tags_absent(&self, keys: &[i16]) -> bool {
        !keys.is_empty()
            && self
                .encoded_view()
                .is_some_and(|bytes| super::BinaryTagCodec::scalar_tags_absent(bytes, keys))
    }

    /// Read a leading c/C attribute without materializing the tag list.
    /// A missing, non-leading, duplicated or unsupported tag returns None,
    /// in which case the caller must use the usual checked getter.
    pub fn pending_leading_byte_tag(&self, key: i16) -> Option<i32> {
        let bytes = self.encoded_view()?;
        let &[a, b, kind, value] = bytes.first_chunk::<4>()?;
        if i16::from_le_bytes([a, b]) != key || !matches!(kind, b'c' | b'C') {
            return None;
        }
        super::BinaryTagCodec::scalar_ids(bytes)?;
        Some(if kind == b'c' {
            i32::from(value as i8)
        } else {
            i32::from(value)
        })
    }

    // Equivalence: EQH-TAG-EDITS
    /// Stage one or two previously absent string tags on a disposable BAM
    /// output record, even if its wire tags arrived out of order. The edits
    /// themselves must be in ascending binary key order. On false the record
    /// is unchanged and the caller should apply the edits with setAttribute.
    pub fn try_insert_unordered_bam_strings(
        &mut self,
        edits: &[(i16, &str)],
        scratch: &mut Vec<u8>,
    ) -> bool {
        if !(1..=2).contains(&edits.len()) {
            return false;
        }
        let mut extra = 0;
        for (i, &(key, value)) in edits.iter().enumerate() {
            let [a, b] = key.to_le_bytes();
            if !a.is_ascii_alphabetic()
                || !b.is_ascii_alphanumeric()
                || [a, b] == *b"CG"
                || (i > 0 && edits[i - 1].0 >= key)
                || value.len() > 4096
                || !value.is_ascii()
                || value.as_bytes().contains(&0)
            {
                return false;
            }
            extra += 4 + value.len();
        }
        let Some((raw, offset)) = self.validated_output_prefix(true) else {
            return false;
        };
        let Some(tags) = raw.bytes.get(offset..) else {
            return false;
        };
        if tags.len() > 4096 || raw.bytes.len() > i32::MAX as usize - 32 - extra {
            return false;
        }
        scratch.clear();
        scratch.reserve(tags.len() + extra);
        if super::BinaryTagCodec::insert_unordered_strings(tags, edits, scratch).is_none() {
            return false;
        }
        self.replace_output_bytes(scratch, offset)
    }

    /// Borrow untouched BAM qualities without materializing a shared SAM
    /// array. A missing or previously exposed field takes the checked getter.
    pub fn pending_bam_qualities(&self) -> Option<&[u8]> {
        self.pending_sequence_bytes().map(|(_, q)| q)
    }

    /// Only for a final read-only pass. Decode untouched BAM bases into
    /// caller storage and borrow their qualities from the same record.
    /// The regular getters must run on None. Never share or retain the
    /// record after substituting this for getters that populate its cache.
    #[doc(hidden)]
    pub fn pending_bam_bases_and_qualities<'a, 'b>(
        &'a self,
        scratch: &'b mut [u8],
    ) -> Option<(&'b [u8], &'a [u8])> {
        if self.retained_bam.as_ref()?.stale {
            return None;
        }
        let (packed, qualities) = self.pending_sequence_bytes()?;
        Self::unpack_final_bases(scratch, packed, qualities)
    }

    fn unpack_final_bases<'a, 'b>(
        scratch: &'b mut [u8],
        packed: &[u8],
        qualities: &'a [u8],
    ) -> Option<(&'b [u8], &'a [u8])> {
        if qualities.is_empty() {
            return None;
        }
        let bases = scratch.get_mut(..qualities.len())?;
        let (pairs, tail) = bases.as_chunks_mut::<2>();
        let (body, last) = packed.split_at(pairs.len());
        super::SAMUtils::unpack_into_pairs(body, pairs);
        if let [base] = tail {
            let mut pair = [[0; 2]];
            super::SAMUtils::unpack_into_pairs(last, &mut pair);
            *base = pair[0][0];
        }
        Some((bases, qualities))
    }

    // Equivalence: EQH-TAG-EDITS
    /// Mask half-open base intervals on a disposable BAM output record.
    /// A false return leaves the record untouched. A normal base/quality
    /// setter would invalidate the entire payload, including the tags.
    /// Normalize their order and integer widths exactly as on re-encoding.
    pub fn try_mask_bam_ranges(
        &mut self,
        ranges: &[(i32, i32)],
        bases: bool,
        quals: bool,
        scratch: &mut Vec<u8>,
    ) -> bool {
        if ranges.is_empty() || !(bases || quals) {
            return false;
        }
        let Some((raw, offset)) = self.validated_output_prefix(true) else {
            return false;
        };
        if ranges
            .iter()
            .any(|&(a, b)| a < 0 || a >= b || b > raw.read_length)
        {
            return false;
        }
        let Some(tags) = raw.bytes.get(offset..) else {
            return false;
        };
        if tags.len() > 4096 {
            return false;
        }
        scratch.clear();
        scratch.reserve(tags.len());
        if super::BinaryTagCodec::insert_unordered_strings(tags, &[], scratch).is_none() {
            return false;
        }
        let pos = raw.bases_offset as usize;
        let qpos = pos + (raw.read_length as usize).div_ceil(2);
        self.edit_output_bytes(scratch, offset, |prefix| {
            for &(start, end) in ranges {
                let (a, b) = (start as usize, end as usize);
                if bases {
                    // N is 0xf. Keep the opposite nibble on odd boundaries.
                    if a & 1 != 0 {
                        prefix[pos + a / 2] |= 0x0f;
                    }
                    prefix[pos + a.div_ceil(2)..pos + b / 2].fill(0xff);
                    if b & 1 != 0 {
                        prefix[pos + b / 2] |= 0xf0;
                    }
                }
                if quals {
                    prefix[qpos + a..qpos + b].fill(0);
                }
            }
        })
    }

    // Equivalence: EQH-TAG-EDITS
    /// Stage a trimmed, disposable BAM output row. Only the caller computes
    /// the new CIGAR and alignment start. Leave normal setters to handle
    /// decoded buffers, non-canonical tags and flow/indel annotations.
    pub fn try_trim_bam_for_output(
        &mut self,
        start: usize,
        length: usize,
        cigar: Cigar,
        scratch: &mut Vec<u8>,
    ) -> Result<(), Cigar> {
        let count = cigar.numCigarElements();
        if !(1..=64).contains(&count)
            || cigar.getReadLength() != length as i32
            || length == 0
            || cigar
                .getCigarElements()
                .iter()
                .any(|e| !(1..=0x0fff_ffff).contains(&e.getLength()))
        {
            return Err(cigar);
        }
        let Some((raw, offset)) = self.validated_output_prefix(true) else {
            return Err(cigar);
        };
        let original = raw.read_length as usize;
        if start > original
            || length > original - start
            || length >= original
            || raw.bytes.len() > i32::MAX as usize - 256
            || self.getHeader().is_some_and(|h| {
                let groups = h.getReadGroups();
                groups.len() > 8 || groups.iter().any(|g| g.getFlowOrder().is_some())
            })
        {
            return Err(cigar);
        }
        let tags = &raw.bytes[offset..];
        if tags.len() > 4096 {
            return Err(cigar);
        }
        let name = raw.name_size as usize;
        let packed = &raw.bytes[raw.bases_offset as usize..offset - original];
        let qualities = &raw.bytes[offset - original + start..offset - original + start + length];
        if qualities.iter().any(|b| *b > i8::MAX as u8) {
            return Err(cigar);
        }
        scratch.clear();
        scratch.reserve(raw.bytes.len() + 8);
        scratch.extend_from_slice(&raw.bytes[..name]);
        for word in super::BinaryCigarCodec::words(&cigar) {
            scratch.extend_from_slice(&word.to_le_bytes());
        }
        let bases = scratch.len();
        let bytes = length.div_ceil(2);
        let src = &packed[start / 2..];
        if start & 1 == 0 {
            scratch.extend_from_slice(&src[..bytes]);
        } else {
            // The first surviving base occupies the low nibble. Pull the
            // next high nibble down and zero the unpaired last nibble.
            for pair in src.windows(2).take(length / 2) {
                scratch.push((pair[0] << 4) | (pair[1] >> 4));
            }
            if length & 1 != 0 {
                scratch.push(src[length / 2] << 4);
            }
        }
        if length & 1 != 0 {
            scratch[bases + bytes - 1] &= 0xf0;
        }
        scratch.extend_from_slice(qualities);
        let next_tags = scratch.len();
        if super::BinaryTagCodec::canonical_trim_tags(tags, scratch).is_none() {
            return Err(cigar);
        }
        let mut deferred = self
            .attributes
            .deferred
            .take()
            .expect("validated BAM attributes");
        let retained = self.retained_bam.as_mut().expect("validated BAM");
        drop(deferred.original);
        let data = Arc::make_mut(&mut retained.original);
        std::mem::swap(&mut data.bytes, scratch);
        data.bases_offset = bases as i32;
        data.read_length = length as i32;
        data.attributes_size = (data.bytes.len() - next_tags) as i32;
        retained.edited = true;
        deferred.original = retained.original.clone();
        deferred.offset = next_tags as i32;
        self.attributes.deferred = Some(deferred);
        self.bam_read_length = Some(length as i32);
        self.bam_cigar_count = Some(count);
        self.cigar = OnceLock::from(cigar);
        self.cigar_text.take();
        self.blocks.take();
        Ok(())
    }

    // Equivalence: EQH-TAG-EDITS
    fn replace_output_bytes(&mut self, bytes: &[u8], offset: usize) -> bool {
        self.edit_output_bytes(bytes, offset, |_| {})
    }

    fn edit_output_bytes(
        &mut self,
        bytes: &[u8],
        offset: usize,
        edit: impl FnOnce(&mut [u8]),
    ) -> bool {
        let Some(raw) = self.retained_bam.as_mut() else {
            return false;
        };
        let Some(mut deferred) = self.attributes.deferred.take() else {
            return false;
        };
        // Release this record's second reference just for the edit. A
        // shallow clone, if present, keeps its original bytes untouched.
        drop(deferred.original);
        let data = Arc::make_mut(&mut raw.original);
        data.bytes.truncate(offset);
        edit(&mut data.bytes);
        data.bytes.reserve_exact(bytes.len());
        data.bytes.extend_from_slice(bytes);
        data.attributes_size = bytes.len() as i32;
        raw.edited = true;
        deferred.original = raw.original.clone();
        self.attributes.deferred = Some(deferred);
        true
    }

    // Equivalence: EQH-TAG-EDITS
    fn validated_output_prefix(&self, multiple: bool) -> Option<(&BAMVariableData, usize)> {
        let raw = self.reusableBAM()?;
        let tags = self.attributes.deferred.as_deref()?;
        if !tags.pending()
            || tags.callback.get().is_some()
            || !std::ptr::eq(tags.original.as_ref(), raw)
            || self.stringency != ValidationStringency::SILENT
            || raw.read_length <= 0
            || raw.bytes.len() > i32::MAX as usize
        {
            return None;
        }
        let offset = usize::try_from(tags.offset).ok()?;
        let end = usize::try_from(raw.name_size).ok()?;
        let name = raw.bytes.get(..end)?;
        let count = usize::try_from(self.bam_cigar_count?).ok()?;
        if name.last() != Some(&0)
            || !name.is_ascii()
            || name.len() <= 1
            || name[..end - 1].contains(&0)
            || count == 0
            || count > 64
            || raw.bases_offset as usize != end + 4 * count
        {
            return None;
        }
        let words = raw.bytes.get(end..end + 4 * count)?;
        if count == 1 {
            let w = u32::from_le_bytes(words.try_into().ok()?);
            if w & 15 != 0 || w >> 4 != raw.read_length as u32 {
                return None;
            }
        } else {
            // Re-encoding ordinary BAM operators preserves their wire words.
            // Exclude S,N (the long-CIGAR sentinel), unknown operators, zero
            // lengths and inconsistent read lengths. CG is rejected by the
            // scalar tag merge before it can change the record.
            if !multiple || (count == 2 && words[0] & 15 == 4 && words[4] & 15 == 3) {
                return None;
            }
            let mut used = 0usize;
            for bytes in words.as_chunks::<4>().0 {
                let w = u32::from_le_bytes(*bytes);
                if w >> 4 == 0 {
                    return None;
                }
                match w & 15 {
                    0 | 1 | 4 | 7 | 8 => used = used.checked_add((w >> 4) as usize)?,
                    2 | 3 | 5 | 6 => (),
                    _ => return None,
                }
            }
            if used != raw.read_length as usize {
                return None;
            }
        }
        let (bases, quals) = self.pending_sequence_bytes()?;
        if end + 4 * count + bases.len() + quals.len() != offset {
            return None;
        }
        Some((raw, offset))
    }

    // Equivalence: EQH-MATE-TAGS
    // Validate both wire prefixes before looking up either mate CIGAR.
    // In particular a two-word S,N sentinel must take the original path
    // without triggering a one-shot CG callback here.
    pub(super) fn stage_mate_tags<'a>(
        &self,
        mate: &Self,
        set_cigar: bool,
        scratch: &'a mut Vec<u8>,
    ) -> Option<(MateTags<'a>, MateTags<'a>)> {
        let (left, l) = self.validated_output_prefix(true)?;
        let (right, r) = mate.validated_output_prefix(true)?;
        scratch.clear();
        mate.append_mate_tags(left, l, set_cigar, scratch)?;
        let split = scratch.len();
        self.append_mate_tags(right, r, set_cigar, scratch)?;
        let (a, b) = scratch.split_at(split);
        Some((
            MateTags {
                offset: l,
                bytes: a,
            },
            MateTags {
                offset: r,
                bytes: b,
            },
        ))
    }

    // Equivalence: EQH-MATE-TAGS
    // Build tags for the opposite record, using this record's MQ and MC.
    fn append_mate_tags(
        &self,
        target: &BAMVariableData,
        offset: usize,
        set_cigar: bool,
        scratch: &mut Vec<u8>,
    ) -> Option<()> {
        let quality = u8::try_from(self.getMappingQuality()).ok()?;
        let mut text = [b'M'; 11];
        let cigar = if !set_cigar {
            None
        } else if self.bam_cigar_count == Some(1) {
            // Prefix validation proved this is a positive full-read M.
            // Format only its decimal length without populating a String
            // cache on a record that may stay in the next sorting run.
            let mut length = self.getReadLength() as u32;
            let mut start = text.len() - 1;
            while length > 0 {
                start -= 1;
                text[start] = b'0' + (length % 10) as u8;
                length /= 10;
            }
            Some(std::str::from_utf8(&text[start..]).ok()?)
        } else {
            Some(self.tryGetCigarString().ok()??)
        };
        let capacity = target
            .bytes
            .len()
            .checked_add(8 + cigar.map_or(0, str::len))?;
        let input = target.bytes.get(offset..)?;
        if input.len() > 4096 || capacity > i32::MAX as usize - 32 {
            return None;
        }
        super::BinaryTagCodec::replace_mate_tags(input, cigar, quality, scratch)
    }

    // Equivalence: EQH-MATE-TAGS
    pub(super) fn commit_mate_tags(&mut self, tags: MateTags<'_>) -> bool {
        self.replace_output_bytes(tags.bytes, tags.offset)
    }

    // Equivalence: EQH-TAG-EDITS
    fn updated_output_bytes(
        &self,
        edits: &[(i16, Option<&str>)],
        scratch: &mut Vec<u8>,
    ) -> Option<usize> {
        if edits.is_empty() {
            return None;
        }
        let (raw, offset) = self.validated_output_prefix(true)?;
        let mut capacity = raw.bytes.len();
        for (i, &(key, value)) in edits.iter().enumerate() {
            if key == i16::from_le_bytes(*b"CG") || (i > 0 && edits[i - 1].0 >= key) {
                return None;
            }
            if let Some(text) = value {
                if !text.is_ascii() || text.as_bytes().contains(&0) {
                    return None;
                }
                capacity = capacity.checked_add(4)?.checked_add(text.len())?;
            }
        }
        if capacity > i32::MAX as usize - 32 {
            return None;
        }
        let tags = raw.bytes.get(offset..)?;
        scratch.clear();
        scratch.reserve(capacity - offset);
        super::BinaryTagCodec::insert_missing_strings(tags, edits, scratch)?;
        Some(offset)
    }

    // Equivalence: EQH-TAG-EDITS
    /// Insert PG on a private, clean BAM record with neither PG nor DT.
    /// Validate the entire edit before touching the record. The returned RG
    /// borrows scratch so the record can immediately be flagged and emitted.
    pub fn try_stage_bam_program<'a>(
        &mut self,
        program: &str,
        scratch: &'a mut Vec<u8>,
    ) -> Option<Option<&'a str>> {
        let (raw, offset) = self.checked_program_prefix(program)?;
        scratch.clear();
        let range =
            super::BinaryTagCodec::stage_program(raw.bytes.get(offset..)?, program, scratch)?;
        self.commit_bam_program(offset, scratch, range)
    }

    // Equivalence: EQH-TAG-EDITS
    /// Allow checked mixed tag tables only on a private final BAM pass.
    /// A rejected record remains untouched for ordinary attribute access.
    #[doc(hidden)]
    pub fn try_stage_final_bam_program<'a>(
        &mut self,
        program: &str,
        scratch: &'a mut Vec<u8>,
    ) -> Option<Option<&'a str>> {
        let (raw, offset) = self.checked_program_prefix(program)?;
        scratch.clear();
        let range = Self::stage_final_program_tags(
            raw.bytes.get(offset..)?,
            raw.read_length,
            program,
            scratch,
        )?;
        self.commit_bam_program(offset, scratch, range)
    }

    fn checked_program_prefix(&self, program: &str) -> Option<(&BAMVariableData, usize)> {
        if program.len() > 60 || !program.is_ascii() || program.as_bytes().contains(&0) {
            return None;
        }
        let (raw, offset) = self.validated_output_prefix(true)?;
        if raw.bytes.len().checked_sub(offset)? > 4096
            || raw.bytes.len() > i32::MAX as usize - 36 - program.len()
        {
            return None;
        }
        Some((raw, offset))
    }

    fn stage_final_program_tags(
        tags: &[u8],
        length: i32,
        program: &str,
        scratch: &mut Vec<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        if tags.len() > 256 {
            let length = usize::try_from(length).ok()?;
            super::BinaryTagCodec::stage_wide_program(tags, length, program, scratch)
        } else {
            super::BinaryTagCodec::stage_program(tags, program, scratch)
        }
    }

    // Equivalence: EQH-TAG-EDITS
    /// Replace one existing PG on a clean, private SILENT BAM record, only
    /// when its exact value is known and DT is absent. An empty PG is a
    /// value, not an absent tag. On success the inner option borrows RG
    /// from scratch. Outer None leaves the record untouched for retry.
    pub fn try_replace_bam_program<'a>(
        &mut self,
        previous: &str,
        replacement: &str,
        scratch: &'a mut Vec<u8>,
    ) -> Option<Option<&'a str>> {
        if replacement.len() > 60
            || !replacement.is_ascii()
            || replacement.as_bytes().contains(&0)
            || !previous.is_ascii()
        {
            return None;
        }
        let (raw, offset) = self.validated_output_prefix(true)?;
        let tags = raw.bytes.get(offset..)?;
        if tags.len() > 4096 || raw.bytes.len() > i32::MAX as usize - 36 - replacement.len() {
            return None;
        }
        scratch.clear();
        let range = super::BinaryTagCodec::replace_program(tags, previous, replacement, scratch)?;
        self.commit_bam_program(offset, scratch, range)
    }

    // Equivalence: EQH-TAG-EDITS
    /// Stage the final BAM tags when removing an absent DT without setting PG.
    /// Preserve any existing PG. Reject present DT and fall back to the usual
    /// getter and setter order. The inner option borrows RG from scratch.
    pub fn try_stage_bam_without_dt<'a>(
        &mut self,
        scratch: &'a mut Vec<u8>,
    ) -> Option<Option<&'a str>> {
        let (raw, offset) = self.validated_output_prefix(true)?;
        let tags = raw.bytes.get(offset..)?;
        if tags.len() > 4096 || raw.bytes.len() > i32::MAX as usize - 32 {
            return None;
        }
        scratch.clear();
        let range = super::BinaryTagCodec::stage_without_dt(tags, scratch)?;
        self.commit_bam_program(offset, scratch, range)
    }

    fn commit_bam_program<'a>(
        &mut self,
        offset: usize,
        scratch: &'a [u8],
        range: Option<std::ops::Range<usize>>,
    ) -> Option<Option<&'a str>> {
        let group = match range {
            Some(r) => Some(std::str::from_utf8(scratch.get(r)?).ok()?),
            None => None,
        };
        // The deferred tag view and the record each own one Arc. Detach the
        // view just for the unique-owner check. Clones keep the old bytes.
        let retained = self.retained_bam.as_mut()?;
        let mut deferred = self.attributes.deferred.take()?;
        drop(deferred.original);
        let changed = if let Some(data) = Arc::get_mut(&mut retained.original) {
            data.bytes.truncate(offset);
            data.bytes.reserve_exact(scratch.len());
            data.bytes.extend_from_slice(scratch);
            data.attributes_size = scratch.len() as i32;
            retained.edited = true;
            true
        } else {
            false
        };
        deferred.original = retained.original.clone();
        self.attributes.deferred = Some(deferred);
        changed.then_some(group)
    }

    /// Whether a tag names a read group, if a STRICT reader has validated the tags and nobody has
    /// decoded them since. Then the header has this group. Otherwise use the regular getter.
    pub fn checked_group_present(&self) -> Option<bool> {
        let tags = self.attributes.deferred.as_deref()?;
        if !tags.validated || tags.callback.get().is_some() {
            return None;
        }
        Some(tags.packed()?.0.contains(SAMTag::RG.getBinaryTag()))
    }

    /// Borrow requested ASCII Z values in key order from an untouched BAM record.
    /// None requires the normal checked getters in the original access order.
    /// This observation leaves the tag cache pending. Only substitute it for
    /// getters on a final read-only pass, since a later shallow clone shares
    /// decoded arrays only after the original attributes have been decoded.
    pub fn pending_bam_ascii_tags<const N: usize>(&self, keys: [i16; N]) -> Option<[&[u8]; N]> {
        super::BinaryTagCodec::ascii_tags(self.encoded_view()?, keys)
    }

    /// Borrow RG and PG without materializing a deferred BAM tag list.
    /// None means the caller must use the normal checked accessors.
    /// The two inner options distinguish absent tags from empty values.
    pub fn pending_group_and_program(&self) -> Option<(Option<&str>, Option<&str>)> {
        let tags = self.encoded_view()?;
        super::BinaryTagCodec::scalar_ids(tags)
            .or_else(|| super::BinaryTagCodec::table_ids(tags, 0))
    }

    /// Set a previously absent RG on a private BAM record bound for
    /// a SAM writer. A later spill must re-encode the tags in binary order,
    /// just like an ordinary setAttribute, not copy the appended wire bytes.
    /// On false nothing changed and the caller should use setAttribute.
    pub fn try_append_missing_read_group(&mut self, group: &str) -> bool {
        if group.len() > 4096 || !group.is_ascii() || group.as_bytes().contains(&0) {
            return false;
        }
        let absent = matches!(self.pending_group_and_program(), Some((None, _)));
        if !absent || self.validated_output_prefix(true).is_none() {
            return false;
        }
        let changed = self.edit_packed_tag(SAMTag::RG.getBinaryTag(), Some(&Value::from(group)));
        if changed {
            self.invalidate_bam();
        }
        changed
    }

    /// The tags in their encoded form, unless a getter has decoded them. Each view of them has to
    /// check the whole block: it can be incomplete or have CG or a key twice.
    fn encoded_view(&self) -> Option<&[u8]> {
        let tags = self.attributes.deferred.as_deref()?;
        if tags.decoded.get().is_some()
            || (tags.callback.get().is_some() && !tags.canonical)
            || self.attributes.without_cg.get().is_some()
            || tags.original.bytes.len() > i32::MAX as usize
        {
            return None;
        }
        tags.original
            .bytes
            .get(usize::try_from(tags.offset).ok()?..)
    }

    /// A positive single-match MC on an untouched, checked scalar tag list.
    /// All other cases, including repeated tags, require normal MC decoding.
    pub fn pending_mate_match_length(&self) -> Option<i32> {
        let (length, bytes) = self.pending_mate_fields()?;
        super::BinaryTagCodec::scalar_ids(bytes)?;
        Some(length)
    }

    /// The same single-match MC plus an optional byte MQ for read metrics.
    /// Any extra tag semantics or malformed input require the ordinary getters.
    #[doc(hidden)]
    pub fn pending_mate_metrics(&self) -> Option<(i32, Option<i32>)> {
        let (length, bytes) = self.pending_mate_fields()?;
        Some((length, super::BinaryTagCodec::scalar_mate_quality(bytes)?))
    }

    fn pending_mate_fields(&self) -> Option<(i32, &[u8])> {
        if self.stringency != ValidationStringency::SILENT {
            return None;
        }
        let bytes = self.encoded_view()?;
        Some((Self::checked_mate_length(bytes)?, bytes))
    }

    pub(super) fn checked_mate_length(bytes: &[u8]) -> Option<i32> {
        let text = bytes.strip_prefix(b"MCZ")?;
        let mut length = 0i32;
        for (i, &b) in text.iter().enumerate().take(10) {
            if b == b'M' && length > 0 && text.get(i + 1) == Some(&0) {
                return Some(length);
            }
            if !b.is_ascii_digit() {
                return None;
            }
            length = length.checked_mul(10)?.checked_add(i32::from(b - b'0'))?;
        }
        None
    }

    pub fn getReadGroup(&self) -> RecordResult<Option<&SAMReadGroupRecord>> {
        let rg = self.castString(SAMTag::RG)?;
        Ok(rg.and_then(|id| self.getHeader()?.getReadGroup(id)))
    }
    // Equivalence: EQH-BAM-METRIC-BATCH
    /// The same lookup as getReadGroup, retaining the immutable header
    /// and its index instead of copying the group's attribute strings.
    pub fn sharedReadGroup(&self) -> RecordResult<Option<(Arc<SAMFileHeader>, usize)>> {
        let index = self.readGroupIndex()?;
        Ok(index.and_then(|index| Some((self.sharedHeader()?.clone(), index))))
    }
    // Equivalence: EQH-BAM-METRIC-BATCH
    /// The index of that group in the header of the record.
    pub fn readGroupIndex(&self) -> RecordResult<Option<usize>> {
        let rg = self.castString(SAMTag::RG)?;
        Ok(rg.and_then(|id| {
            let header = self.getHeader()?;
            let index = header.groupIndex(Some(id))?;
            header.getReadGroups().get(index).map(|_| index)
        }))
    }
    pub fn getFlags(&self) -> i32 {
        self.flags
    }
    pub fn setFlags(&mut self, flags: i32) {
        self.flags = flags;
    }
    pub fn getSAMFlags(&self) -> HashSet<SAMFlag> {
        SAMFlag::getFlags(self.flags)
    }
    fn setFlag(&mut self, value: bool, flag: SAMFlag) {
        if value {
            self.flags |= flag.intValue();
        } else {
            self.flags &= !flag.intValue();
        }
    }
    flag!(getReadPairedFlag, setReadPairedFlag, READ_PAIRED);
    flag!(paired getProperPairFlag,setProperPairFlag,PROPER_PAIR);
    flag!(getReadUnmappedFlag, setReadUnmappedFlag, READ_UNMAPPED);
    flag!(paired getMateUnmappedFlag,setMateUnmappedFlag,MATE_UNMAPPED);
    flag!(
        getReadNegativeStrandFlag,
        setReadNegativeStrandFlag,
        READ_REVERSE_STRAND
    );
    flag!(paired getMateNegativeStrandFlag,setMateNegativeStrandFlag,MATE_REVERSE_STRAND);
    flag!(paired getFirstOfPairFlag,setFirstOfPairFlag,FIRST_OF_PAIR);
    flag!(paired getSecondOfPairFlag,setSecondOfPairFlag,SECOND_OF_PAIR);
    flag!(
        isSecondaryAlignment,
        setSecondaryAlignment,
        SECONDARY_ALIGNMENT
    );
    flag!(
        getSupplementaryAlignmentFlag,
        setSupplementaryAlignmentFlag,
        SUPPLEMENTARY_ALIGNMENT
    );
    flag!(
        getReadFailsVendorQualityCheckFlag,
        setReadFailsVendorQualityCheckFlag,
        READ_FAILS_VENDOR_QUALITY_CHECK
    );
    flag!(getDuplicateReadFlag, setDuplicateReadFlag, DUPLICATE_READ);

    #[deprecated(note = "Use setReadUnmappedFlag")]
    pub fn setReadUmappedFlag(&mut self, value: bool) {
        self.setReadUnmappedFlag(value);
    }
    #[deprecated(note = "Use setSecondaryAlignment")]
    pub fn setNotPrimaryAlignmentFlag(&mut self, value: bool) {
        self.setSecondaryAlignment(value);
    }
    #[deprecated(note = "Use isSecondaryAlignment")]
    pub fn getNotPrimaryAlignmentFlag(&self) -> bool {
        self.isSecondaryAlignment()
    }
    pub fn isSecondaryOrSupplementary(&self) -> bool {
        self.isSecondaryAlignment() || self.getSupplementaryAlignmentFlag()
    }

    pub fn getValidationStringency(&self) -> ValidationStringency {
        self.stringency
    }
    pub fn setValidationStringency(&mut self, value: ValidationStringency) {
        self.stringency = value;
        if let Some(tags) = &mut self.attributes.deferred {
            tags.policy = value;
        }
    }
    pub fn getFileSource(&self) -> Option<&SAMFileSource> {
        self.source.as_deref()
    }
    pub fn setFileSource(&mut self, value: impl Into<Option<Arc<SAMFileSource>>>) {
        self.source = value.into();
    }
    pub fn getVariableBinaryRepresentation(&self) -> Option<&[u8]> {
        self.reusableBAM().map(|data| data.bytes.as_slice())
    }
    pub fn getAttributesBinarySize(&self) -> i32 {
        self.reusableBAM().map_or(-1, |data| data.attributes_size)
    }
    // A tag-only edit invalidates the whole variable block. The sequence
    // and qualities may still be pristine. Never use original bytes after
    // either array was exposed: a shallow clone could have mutated it.
    pub(super) fn pending_sequence_bytes(&self) -> Option<(&[u8], &[u8])> {
        let raw = self.pendingBAM()?;
        if self.sequence_handed_out(self.retained_bam.as_ref()?)
            || self.bam_read_length != Some(raw.read_length)
        {
            return None;
        }
        let length = usize::try_from(raw.read_length).ok()?;
        let bytes = raw.bytes.get(usize::try_from(raw.bases_offset).ok()?..)?;
        let (packed, rest) = bytes.split_at_checked(length.div_ceil(2))?;
        let qualities = rest.get(..length)?;
        // Re-encoding clears the unused nibble and canonicalizes missing
        // qualities. Leave both exceptional cases to the regular encoder.
        if (length % 2 == 1 && packed.last()? & 0x0f != 0) || qualities.first() == Some(&0xff) {
            return None;
        }
        Some((packed, qualities))
    }

    /// Whether the CIGAR and the tags can still be those of a BAM file.
    pub(crate) fn hasVariableBytes(&self) -> bool {
        self.retained_bam.is_some()
    }

    // Equivalence: EQH-COUNT-BASES
    /// Borrow packed BAM bases (high nibble first) and one score per base.
    /// Strict validation may already have read the qualities. In that case
    /// use the current scores, including any edits to a shared buffer.
    pub fn packed_bases_and_qualities(&self) -> Option<(&[u8], &[u8])> {
        let Some(qualities) = &self.qualities else {
            return self.pending_sequence_bytes();
        };
        let raw = self.pendingBAM()?;
        let cache = self.retained_bam.as_ref()?.recovered.as_ref()?;
        if self.bases.is_some() || cache.bases.get().is_some() {
            return None;
        }
        let scores = RecordBytes::current(qualities);
        if usize::try_from(raw.read_length).ok()? != scores.len() {
            return None;
        }
        let bytes = raw.bytes.get(usize::try_from(raw.bases_offset).ok()?..)?;
        Some((bytes.get(..scores.len().div_ceil(2))?, scores))
    }

    fn reusableBAM(&self) -> Option<&BAMVariableData> {
        if self.attributes.without_cg.get().is_some() {
            return None;
        }
        self.retained_bam
            .as_ref()
            .filter(|data| !data.stale && data.eager.get().is_none())
            // After a change of tags HTSJDK writes bases and qualities that were edited in place.
            .filter(|data| !data.edited || !self.sequence_handed_out(data))
            .map(|data| data.original.as_ref())
    }

    /// Whether someone can have edited the bases or the qualities in place.
    fn sequence_handed_out(&self, data: &RetainedBAM) -> bool {
        self.bases.is_some()
            || self.qualities.is_some()
            || data
                .recovered
                .as_ref()
                .is_none_or(|cache| cache.bases.get().is_some() || cache.qualities.get().is_some())
    }
    // Java marks the binary block stale for writers but can still decode
    // fields from it until eagerDecode. Normal SAM records have no backing.
    fn invalidate_bam(&mut self) {
        if let Some(raw) = &mut self.retained_bam {
            raw.stale = true;
        }
    }
    fn reset_bam_field(&mut self, missing: bool) -> Option<&mut RecoveredFields> {
        let raw = self.retained_bam.as_mut()?;
        raw.stale = true;
        if missing && raw.eager.get().is_none() {
            Some(raw.recovered.get_or_insert_with(Box::default).as_mut())
        } else {
            raw.recovered.as_deref_mut()
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn retainBAM(
        &mut self,
        bytes: Option<Vec<u8>>,
        attributes_size: i32,
        name_size: i16,
        bases_offset: i32,
        read_length: i32,
        read_length_valid: bool,
        name_length_valid: bool,
        stale: bool,
    ) {
        self.bam_read_length = read_length_valid.then_some(read_length);
        self.retained_bam = bytes.map(|bytes| RetainedBAM {
            original: Arc::new(BAMVariableData {
                bytes,
                attributes_size,
                name_size,
                bases_offset,
                read_length,
            }),
            name_length_valid,
            stale,
            edited: false,
            // Each pending field gets its own lazy cache per shallow copy.
            // Already-decoded fields keep sharing their Arc on clone.
            recovered: (self.name.is_none() || self.bases.is_none() || self.qualities.is_none())
                .then(Box::default),
            eager: OnceLock::new(),
        });
    }

    pub(super) fn retainCigarCount(&mut self, count: i32) {
        self.bam_cigar_count = Some(count);
    }

    // A cached CIGAR count does not imply the frame contains the words.
    fn wireCigarWords(&self) -> RecordResult<Option<&[u8]>> {
        let (Some(_), Some(raw)) = (self.bam_cigar_count, &self.retained_bam) else {
            return Ok(None);
        };
        let original = &raw.original;
        original
            .bytes
            .get(original.name_size as usize..original.bases_offset as usize)
            .map(Some)
            .ok_or(RecordError::TruncatedCigar)
    }

    fn replaceCigar(&mut self) {
        // A failed expansion has already read the tags. A replacement
        // CIGAR must not be parsed later by a second callback on that list.
        if let Some(tags) = self.attributes.deferred.as_ref() {
            if !tags.pending() {
                let _ = tags.callback.set(());
            }
        }
        self.bam_cigar_count = None;
        self.invalidate_bam();
        self.blocks.take();
    }

    // Equivalence: EQH-EAGER-SCALARS
    /// Save the value of the decoded list in the same form as after a tag edit.
    pub(super) fn set_eager_scalar_tags(&mut self, input: &[u8], index: &ScalarTags) -> bool {
        let mut bytes = Vec::with_capacity(input.len());
        let Some(index) = index.rewrite(input, &[], &mut bytes) else {
            return false;
        };
        self.attributes.deferred = Some(Box::new(DeferredTags::encoded(
            bytes,
            index,
            self.stringency,
        )));
        true
    }

    // Equivalence: EQH-CRAM-STAGING
    /// A checked block on a plain record needs neither a BAM callback nor
    /// a linked list when the CRAM writer consumes its values.
    pub(super) fn cram_scalars(&self) -> Option<(&ScalarTags, &[u8])> {
        let tags = self.attributes.deferred.as_deref()?;
        tags.callback.get()?;
        tags.packed()
    }

    // Equivalence: EQH-CRAM-AHEAD
    /// The caller constructs a fresh plain record. The fields came from a
    /// CRAM dictionary, so their order and integer widths need not be canonical.
    pub(super) fn set_cram_tags(&mut self, bytes: Vec<u8>) -> bool {
        let Some(index) = ScalarTags::skim(&bytes) else {
            return false;
        };
        let mut tags = DeferredTags::encoded(bytes, index, self.stringency);
        tags.canonical = false;
        self.attributes.deferred = Some(Box::new(tags));
        true
    }

    pub(super) fn deferBAMAttributes(&mut self, offset: i32, scalars: Option<Box<ScalarTags>>) {
        if let Some(raw) = &self.retained_bam {
            // Even an empty tag block is pending until the first tag access.
            // This distinction controls whether clear must check the CIGAR.
            self.attributes.deferred = Some(Box::new(DeferredTags {
                original: raw.original.clone(),
                offset,
                canonical: false,
                validated: scalars.is_some() && self.stringency == ValidationStringency::STRICT,
                policy: self.stringency,
                scalars: scalars.map_or_else(OnceLock::new, |index| OnceLock::from(Some(index))),
                decoded: OnceLock::new(),
                reported: OnceLock::new(),
                callback: OnceLock::new(),
            }));
        }
    }

    // Calling through the attribute list directly avoids recursion when
    // the tag getter triggered this first CIGAR access.
    fn expandCG(&self, sentinel: &Cigar) -> RecordResult<Option<Cigar>> {
        // Concurrent readers must resolve against the original tag list,
        // even if another reader has already hidden CG from public getters.
        let Some(head) = self.attributes.tryOriginalTags()? else {
            return Ok(None);
        };
        let key = SAMTag::CG.getBinaryTag();
        let Some(node) = head.find(key) else {
            return Ok(None);
        };
        let logical = super::BAMRecord::decodeCG(sentinel, node.value())?;
        self.attributes
            .without_cg
            .get_or_init(|| head.clone().remove(key).map(Box::new));
        Ok(Some(logical))
    }

    // Equivalence: EQH-TEXT-FIELDS
    // Newly parsed, sorted SAM tags can link directly to their predecessor.
    // Never replace state supplied by the factory or a lazy BAM decoder.
    pub(super) fn take_sorted_text_tags<'a>(
        &mut self,
        codec: &TextTagCodec,
        fields: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
    ) {
        if self.retained_bam.is_some()
            || self.attributes.attributes.is_some()
            || self.attributes.deferred.is_some()
            || self.attributes.without_cg.get().is_some()
        {
            return;
        }
        let mut next = |previous: Option<i16>| {
            let text = *fields.peek()?;
            if let (Some(last), &[lo, hi, ..]) = (previous, text.as_bytes()) {
                if i16::from_le_bytes([lo, hi]) <= last {
                    return None;
                }
            }
            // Only signed i32 and String succeed. Keep the first duplicate,
            // unordered or unsupported tag for the original setter.
            let (key, value) = codec.simple_record_tag(text)?;
            fields.next();
            Some(Node::decoded(key, value, false))
        };
        let Some(mut head) = next(None) else {
            return;
        };
        let mut tail = &mut head;
        while let Some(node) = next(Some(tail.tag())) {
            tail = tail.append(node);
        }
        self.attributes.setAttributes(Some(head));
    }

    // Equivalence: EQH-PACKED-TAGS
    // SILENT first checks the packed block at first lookup. A successful
    // skim proves CG absent, otherwise run the original one-shot callback.
    fn prepareLookup(&self) -> Result<(), Error> {
        if self
            .attributes
            .deferred
            .as_deref()
            .is_some_and(DeferredTags::checkScalars)
        {
            return Ok(());
        }
        self.prepareTags()
    }

    /// Whether a getter of this record has an error in store that it reports only once: the tags
    /// cannot be decoded, a long CIGAR cannot be taken out of them, or the CIGAR is not valid. With
    /// LENIENT, the report of the last one is a message. After the report the getters behave as if
    /// there were no such tags, or as if the CIGAR were valid.
    ///
    /// A caller that can give this record to other code after a failure asks here first, and so
    /// does one that reads it before its turn. They call none of these getters if the answer is
    /// true. The answer takes no error away and prints nothing. Errors that every call repeats,
    /// such as those of the name, the bases and the qualities, need no question. The answer can be
    /// true for them.
    pub fn hasPendingError(&self) -> bool {
        // Only a new CIGAR is validated.
        let new_cigar = self.cigar.get().is_none() && self.shouldValidateCigar();
        (new_cigar || self.hasPendingTagError()) && {
            let mut copy = self.clone();
            if copy.stringency == ValidationStringency::LENIENT {
                // It would print the error.
                copy.stringency = ValidationStringency::STRICT;
            }
            copy.prepareTags().is_err() || copy.getCigarOrNull().is_err()
        }
    }

    /// A copy with the same errors in store, whose getters print nothing.
    fn copy_for_trial(&self) -> Self {
        let mut copy = self.clone();
        if copy.stringency == ValidationStringency::LENIENT {
            copy.stringency = ValidationStringency::SILENT;
        }
        copy
    }

    /// Whether the next getter of a tag can fail for a reason that is reported only once: the tags
    /// cannot be decoded, or a CG tag has not become the CIGAR yet. The report is left to the getter.
    pub fn hasPendingTagError(&self) -> bool {
        let Some(tags) = self.attributes.deferred.as_deref() else {
            return false;
        };
        if tags.checkScalars() {
            return false;
        }
        match self.attributes.originalTags() {
            Ok(Some(head)) => {
                tags.callback.get().is_none()
                    && self.cigar.get().is_none()
                    && head.find(SAMTag::CG.getBinaryTag()).is_some()
            }
            Ok(None) => false,
            Err(_) => true,
        }
    }

    fn prepareTags(&self) -> Result<(), Error> {
        let Some(tags) = self.attributes.deferred.as_deref() else {
            return Ok(());
        };
        // Publish the tag list only after resolving a possible CG. Other
        // readers wait for the callback and cannot observe a transient CG.
        // An error belongs to the first caller only. The CIGAR getter uses
        // the underlying tag list directly and never waits on this lock.
        let mut result = Ok(());
        tags.callback.get_or_init(|| {
            result = self
                .attributes
                .hasAttribute(SAMTag::CG)
                .and_then(|present| {
                    if present {
                        self.getCigarOrNull().map_err(|e| Error::Binary {
                            class_name: e.className(),
                            message: e.getMessageOrNull().map(str::to_owned),
                        })?;
                    }
                    Ok(())
                });
        });
        result
    }
    pub fn tryGetBinaryAttributes(&self) -> Result<Option<&Node>, Error> {
        self.prepareTags()?;
        self.attributes.tryGetBinaryAttributes()
    }
    pub fn getBinaryAttributes(&self) -> Option<&Node> {
        if let Some(tags) = self.attributes.deferred.as_deref() {
            // Leave a malformed tag block for the next checked getter, and a malformed long CIGAR.
            tags.decode().as_ref().ok()?;
            if self.hasPendingTagError() && self.copy_for_trial().prepareTags().is_err() {
                return None;
            }
            self.prepareTags().ok()?;
        }
        self.attributes.getBinaryAttributes()
    }
    pub fn getAttributes(&self) -> Result<Vec<SAMTagAndValue>, Error> {
        self.prepareTags()?;
        self.attributes.getAttributes()
    }
    pub fn textTags(&self) -> Result<Vec<String>, Error> {
        self.prepareTags()?;
        self.attributes.textTags()
    }
    record_tag_getters! {
        hasAttribute => bool, getAttribute => Option<&Value>,
        getIntegerAttribute => Option<i32>, getShortAttribute => Option<i16>,
        getByteAttribute => Option<i8>, getUnsignedIntegerAttribute => Option<i64>,
        getStringAttribute => Option<&str>, getCharacterAttribute => Option<u16>,
        getFloatAttribute => Option<f32>,
        getByteArrayAttribute => Option<&SAMTagArray<u8>>,
        getUnsignedByteArrayAttribute => Option<&SAMTagArray<u8>>,
        getSignedByteArrayAttribute => Option<&SAMTagArray<u8>>,
        getUnsignedShortArrayAttribute => Option<&SAMTagArray<i16>>,
        getSignedShortArrayAttribute => Option<&SAMTagArray<i16>>,
        getUnsignedIntArrayAttribute => Option<&SAMTagArray<i32>>,
        getSignedIntArrayAttribute => Option<&SAMTagArray<i32>>,
        getFloatArrayAttribute => Option<&SAMTagArray<f32>>,
    }

    // The original signedness query inspects the list directly. It does
    // not call the normal tag getter to initialize a pending BAM list.
    pub fn isUnsignedArrayAttribute(&self, key: impl SAMAttributeKey) -> Result<bool, Error> {
        if self
            .attributes
            .deferred
            .as_ref()
            .is_some_and(|tags| tags.pending() || matches!(tags.decoded.get(), Some(Err(_))))
        {
            return SAMRecordAttributes::new().isUnsignedArrayAttribute(key);
        }
        self.attributes.isUnsignedArrayAttribute(key)
    }

    pub fn setDecodedTag(&mut self, entry: DecodedTag) -> Result<(), Error> {
        let (key, flagged) = entry.intoParts();
        self.setAttributeWithSign(key, Some(flagged.value), flagged.isUnsignedArray)
    }
    /// Use tryClearAttributes to distinguish a decoding failure from a
    /// successful clear. A failed clear leaves the tags available for retry.
    pub fn clearAttributes(&mut self) {
        let _ = self.tryClearAttributes();
    }

    /// Clear tags with BAMRecord's checked ordering. While the attributes
    /// are still pending, resolve the CIGAR first to preserve a possible CG.
    /// A CIGAR decoding error leaves the original block and tags unchanged.
    /// A prior tag read, even one that failed, skips this CIGAR check.
    pub fn tryClearAttributes(&mut self) -> RecordResult<()> {
        if self
            .attributes
            .deferred
            .as_ref()
            .is_some_and(|tags| tags.pending())
        {
            self.getCigarOrNull()?;
        }
        self.invalidate_bam();
        self.attributes.clearAttributes();
        Ok(())
    }

    // The Java overrides mark the variable data stale only when the
    // attribute setter succeeds. A rejected key must leave it usable.
    pub fn setAttribute(
        &mut self,
        key: impl SAMAttributeKey,
        value: impl Into<Option<Value>>,
    ) -> Result<(), Error> {
        self.setAttributeWithSign(key, value.into(), false)
    }
    pub fn setAttributeWithSign(
        &mut self,
        key: impl SAMAttributeKey,
        value: Option<Value>,
        unsigned: bool,
    ) -> Result<(), Error> {
        if self.attributes.deferred.is_some() {
            let tag = key.binaryTag()?;
            if !unsigned && self.edit_packed_tag(tag, value.as_ref()) {
                self.invalidate_bam();
                return Ok(());
            }
            self.prepareTags()?;
        }
        self.attributes.setAttributeWithSign(key, value, unsigned)?;
        self.invalidate_bam();
        Ok(())
    }

    /// Equivalent to a change of the list. Return false if that is necessary.
    fn edit_packed_tag(&mut self, tag: i16, value: Option<&Value>) -> bool {
        let mut field = Vec::new();
        if let Some(value) = value {
            if tag == SAMTag::CG.getBinaryTag()
                || (tag == SAMTag::RG.getBinaryTag() && !matches!(value, Value::String(_)))
                || encode_tag(tag, value, &mut field).is_none()
            {
                return false;
            }
        }
        let tags = self.attributes.deferred.as_deref_mut();
        tags.is_some_and(|tags| tags.replace(tag, &field))
            || self.edit_packed_tags(&[(tag, &field)])
    }

    // Equivalence: EQH-PACKED-EDITS
    fn edit_packed_tags(&mut self, edits: &[(i16, &[u8])]) -> bool {
        let Some(tags) = self.attributes.deferred.as_deref_mut() else {
            return false;
        };
        tags.checkScalars();
        let Some((index, bytes)) = tags.indexed() else {
            return false;
        };
        let added: usize = edits.iter().map(|edit| edit.1.len()).sum();
        let mut out = Vec::with_capacity(bytes.len() + added);
        let Some(index) = index.rewrite(bytes, edits, &mut out) else {
            return false;
        };
        *tags = DeferredTags::encoded(out, index, tags.policy);
        true
    }

    // Equivalence: EQH-PACKED-EDITS
    /// Set the tags of `source` that `select` accepts, like a call of `setAttribute` for
    /// each entry of its `getAttributes`. `select` is asked once for each tag at most.
    pub fn set_tags_from(
        &mut self,
        source: &Self,
        select: impl Fn(&str) -> bool,
    ) -> Result<(), Error> {
        source.prepareLookup()?;
        let mut chosen = None;
        if self.copy_packed_tags(source, &select, &mut chosen) {
            return Ok(());
        }
        for entry in source.getAttributes()? {
            let accepted = match &chosen {
                Some(tags) => {
                    SAMTag::makeBinaryTag(&entry.tag).is_ok_and(|tag| tags.contains(&tag))
                }
                None => select(&entry.tag),
            };
            if accepted {
                self.setAttribute(entry.tag.as_str(), entry.value)?;
            }
        }
        Ok(())
    }

    /// False if the caller has to set the tags. `chosen` then has those that `select` has accepted,
    /// unless it has not been asked.
    fn copy_packed_tags(
        &mut self,
        source: &Self,
        select: &impl Fn(&str) -> bool,
        chosen: &mut Option<Vec<i16>>,
    ) -> bool {
        let tags = source.attributes.deferred.as_deref();
        let Some((index, bytes)) = tags.and_then(DeferredTags::indexed) else {
            return false;
        };
        let mut order = index.fields(bytes);
        order.sort_unstable_by_key(|field| field.0);
        // Other names are not the same as text and as a number.
        if self.attributes.deferred.is_none()
            || order.iter().any(|(_, field)| !field[..2].is_ascii())
        {
            return false;
        }
        order.retain(|(_, field)| std::str::from_utf8(&field[..2]).is_ok_and(select));
        let done = order.is_empty() || self.edit_packed_tags(&order);
        if !done {
            *chosen = Some(order.iter().map(|field| field.0).collect());
        } else if !order.is_empty() {
            self.invalidate_bam();
        }
        done
    }

    // Equivalence: EQH-PACKED-EDITS
    /// The tags as a writer puts them out, unless it has to go through their list.
    pub(super) fn encoded_tags(&self) -> Result<Option<Cow<'_, [u8]>>, Error> {
        if self.attributes.deferred.is_none() {
            return Ok(None);
        }
        self.prepareLookup()?;
        let Some(tags) = self.attributes.deferred.as_deref() else {
            return Ok(None);
        };
        if tags.canonical {
            return Ok(tags.indexed().map(|(_, bytes)| Cow::Borrowed(bytes)));
        }
        Ok(tags.packed().and_then(|(index, bytes)| {
            let mut out = Vec::with_capacity(bytes.len());
            index.rewrite(bytes, &[], &mut out)?;
            Some(Cow::Owned(out))
        }))
    }
    pub fn setUnsignedArrayAttribute(
        &mut self,
        key: impl SAMAttributeKey,
        value: impl Into<Value>,
    ) -> Result<(), Error> {
        let value = value.into();
        if !matches!(
            &value,
            Value::ByteArray(_) | Value::ShortArray(_) | Value::IntArray(_) | Value::FloatArray(_)
        ) {
            return Err(Error::IllegalArgument(format!(
                "Non-array passed to setUnsignedArrayAttribute for tag {}",
                key.tagName()?
            )));
        }
        self.setAttributeWithSign(key, Some(value), true)
    }
}

impl SAMRecord {
    fn missingHeader() -> RecordError {
        RecordError::IllegalState(
            "A non-null SAMFileHeader is required to resolve the reference index or name".into(),
        )
    }
    pub fn resolveIndexFromName(
        name: &str,
        header: Option<&SAMFileHeader>,
        strict: bool,
    ) -> RecordResult<Option<i32>> {
        if name == Self::NO_ALIGNMENT_REFERENCE_NAME {
            return Ok(Some(-1));
        }
        let index = header
            .ok_or_else(Self::missingHeader)?
            .getSequenceIndex(name);
        if index != -1 {
            Ok(Some(index))
        } else if strict {
            Err(RecordError::IllegalArgument(format!(
                "Reference index for '{name}' not found in sequence dictionary."
            )))
        } else {
            Ok(None)
        }
    }
    pub fn resolveNameFromIndex(index: i32, header: Option<&SAMFileHeader>) -> RecordResult<&str> {
        Self::sharedReferenceName(index, header).map(AsRef::as_ref)
    }
    pub(super) fn sharedReferenceName(
        index: i32,
        header: Option<&SAMFileHeader>,
    ) -> RecordResult<&Arc<str>> {
        if index == Self::NO_ALIGNMENT_REFERENCE_INDEX {
            return Ok(Reference::unmapped());
        }
        header
            .ok_or_else(Self::missingHeader)?
            .getSequenceByIndex(index)
            .and_then(|s| s.sharedSequenceName())
            .ok_or_else(|| {
                RecordError::IllegalArgument(format!(
                    "Reference name for '{index}' not found in sequence dictionary."
                ))
            })
    }
    pub(crate) fn sharedHeader(&self) -> Option<&Arc<SAMFileHeader>> {
        self.header.as_ref()
    }
    pub fn getHeader(&self) -> Option<&SAMFileHeader> {
        self.header.as_deref()
    }
    pub fn setHeader(&mut self, header: impl Into<Option<Arc<SAMFileHeader>>>) -> RecordResult<()> {
        self.header = header.into();
        if let Some(h) = self.header.as_deref() {
            self.reference
                .set_name(&self.reference.name.clone(), Some(h))?;
            self.mate.set_name(&self.mate.name.clone(), Some(h))?;
        } else {
            self.reference.set_index(None);
            self.mate.set_index(None);
        }
        Ok(())
    }
    /// Resolve both names before modifying either index. Strict reassignment
    /// retains an alias, whereas setHeader canonicalizes each resolved name.
    pub fn setHeaderStrict(
        &mut self,
        header: impl Into<Option<Arc<SAMFileHeader>>>,
    ) -> RecordResult<()> {
        let header = header.into();
        let (r, m) = if let Some(h) = header.as_deref() {
            (
                Self::resolveIndexFromName(self.getReferenceName(), Some(h), true)?,
                Self::resolveIndexFromName(self.getMateReferenceName(), Some(h), true)?,
            )
        } else {
            (None, None)
        };
        self.reference.set_index(r);
        self.mate.set_index(m);
        self.header = header;
        Ok(())
    }
    // Equivalence: EQH-WRITER-ORDER
    /// Reuse the last successful name lookup for this writer's immutable
    /// output dictionary. Never trust an index from an input header.
    pub(super) fn bind_writer_header(
        &mut self,
        header: &Arc<SAMFileHeader>,
        last: &mut Option<(String, i32)>,
    ) -> RecordResult<()> {
        if let Some((name, index)) = last.as_ref() {
            if name == self.getReferenceName() {
                // Resolve both names before committing either index. Retain
                // aliases, including on a failed lookup of the mate.
                let mate = if Arc::ptr_eq(&self.reference.name, &self.mate.name) {
                    Some(*index)
                } else {
                    Self::resolveIndexFromName(self.getMateReferenceName(), Some(header), true)?
                };
                self.reference.set_index(Some(*index));
                self.mate.set_index(mate);
                self.header = Some(Arc::clone(header));
                return Ok(());
            }
        }
        self.setHeaderStrict(Arc::clone(header))?;
        if let Some(&i) = self.reference.index.get() {
            if i != -1 {
                let (name, index) = last.get_or_insert_with(|| (String::new(), i));
                self.getReferenceName().clone_into(name);
                *index = i;
            }
        }
        Ok(())
    }

    pub fn getReferenceName(&self) -> &str {
        &self.reference.name
    }
    pub(crate) fn shared_reference_name(&self) -> &Arc<str> {
        &self.reference.name
    }
    pub fn setReferenceName<'a>(&mut self, name: impl Into<Option<&'a str>>) -> RecordResult<()> {
        let name=name.into().ok_or_else(||RecordError::IllegalArgument(
            "Reference name must not be null. Use SAMRecord.NO_ALIGNMENT_REFERENCE_NAME to reset the reference name.".into()))?;
        self.reference.set_name(name, self.header.as_deref())
    }
    pub fn getMateReferenceName(&self) -> &str {
        &self.mate.name
    }
    pub fn setMateReferenceName<'a>(
        &mut self,
        name: impl Into<Option<&'a str>>,
    ) -> RecordResult<()> {
        let name=name.into().ok_or_else(||RecordError::IllegalArgument(
            "Mate reference name must not be null. Use SAMRecord.NO_ALIGNMENT_REFERENCE_NAME to reset the mate reference name.".into()))?;
        self.mate.set_name(name, self.header.as_deref())
    }
    // SAM uses "=" to name the read's own reference. Keep the same
    // dictionary lookup as setMateReferenceName, without a temporary String.
    pub(super) fn set_mate_reference_from_read(&mut self) -> RecordResult<()> {
        self.mate
            .set_name(self.reference.name.as_ref(), self.header.as_deref())
    }
    pub(super) fn resolved_bam_indices(&self) -> Option<(i32, i32)> {
        Some((*self.reference.index.get()?, *self.mate.index.get()?))
    }
    pub fn getReferenceIndex(&self) -> RecordResult<i32> {
        self.reference.index(self.getHeader())
    }
    pub fn getMateReferenceIndex(&self) -> RecordResult<i32> {
        self.mate.index(self.getHeader())
    }
    pub fn setReferenceIndex(&mut self, index: i32) -> RecordResult<()> {
        let name = Self::sharedReferenceName(index, self.header.as_deref())?;
        self.reference.name = Arc::clone(name);
        self.reference.set_index(Some(index));
        Ok(())
    }
    pub fn setMateReferenceIndex(&mut self, index: i32) -> RecordResult<()> {
        let name = Self::sharedReferenceName(index, self.header.as_deref())?;
        self.mate.name = Arc::clone(name);
        self.mate.set_index(Some(index));
        Ok(())
    }

    pub fn getMappingQuality(&self) -> i32 {
        self.mapq
    }
    pub fn setMappingQuality(&mut self, v: i32) {
        self.mapq = v;
    }
    pub fn getMateAlignmentStart(&self) -> i32 {
        self.mate_start
    }
    pub fn setMateAlignmentStart(&mut self, v: i32) {
        self.mate_start = v;
    }
    pub fn getInferredInsertSize(&self) -> i32 {
        self.insert_size
    }
    pub fn setInferredInsertSize(&mut self, v: i32) {
        self.insert_size = v;
    }
    pub fn getAlignmentStart(&self) -> i32 {
        self.start
    }
    pub fn setAlignmentStart(&mut self, v: i32) {
        self.start = v;
        self.blocks.take();
    }
    pub fn getAlignmentEnd(&self) -> RecordResult<i32> {
        if self.getReadUnmappedFlag() {
            return Ok(Self::NO_ALIGNMENT_START);
        }
        Ok(self
            .start
            .wrapping_add(self.getCigar()?.getReferenceLength())
            .wrapping_sub(1))
    }
    pub fn getContig(&self) -> Option<&str> {
        (!self.getReadUnmappedFlag()).then_some(self.getReferenceName())
    }
    pub fn getStart(&self) -> i32 {
        self.getAlignmentStart()
    }
    pub fn getEnd(&self) -> RecordResult<i32> {
        self.getAlignmentEnd()
    }
    pub fn getUnclippedStart(&self) -> RecordResult<i32> {
        Ok(self
            .getCigar()?
            .getCigarElements()
            .iter()
            .take_while(|e| e.getOperator().isClipping())
            .fold(self.start, |p, e| p.wrapping_sub(e.getLength())))
    }
    pub fn getUnclippedEnd(&self) -> RecordResult<i32> {
        let end = self.getAlignmentEnd()?;
        Ok(self
            .getCigar()?
            .getCigarElements()
            .iter()
            .rev()
            .take_while(|e| e.getOperator().isClipping())
            .fold(end, |p, e| p.wrapping_add(e.getLength())))
    }

    pub fn setCigarString<'a>(&mut self, text: impl Into<Option<&'a str>>) {
        self.replaceCigar();
        self.cigar_text = text
            .into()
            .map(|s| OnceLock::from(Box::<str>::from(s)))
            .unwrap_or_default();
        self.cigar.take();
    }
    /// Optional view for existing callers. Use tryGetCigarString to
    /// distinguish a missing CIGAR from an error in a retained BAM record.
    /// An error that is reported only once stays for the next checked getter.
    pub fn getCigarString(&self) -> Option<&str> {
        let decoded = self.cigar_text.get().is_some() || self.cigar.get().is_some();
        let trial = || self.copy_for_trial().getCigarOrNull().is_err();
        if !decoded && self.hasPendingError() && trial() {
            return None;
        }
        self.tryGetCigarString().ok().flatten()
    }
    pub fn tryGetCigarString(&self) -> RecordResult<Option<&str>> {
        if let Some(s) = self.cigar_text.get() {
            return Ok(Some(s));
        }
        Ok(self.getCigarOrNull()?.map(|cigar| {
            self.cigar_text
                .get_or_init(|| TextCigarCodec::encode(cigar).into_boxed_str())
                .as_ref()
        }))
    }
    pub fn setCigar(&mut self, cigar: impl Into<Option<Cigar>>) {
        self.replaceCigar();
        self.cigar = cigar.into().map(OnceLock::from).unwrap_or_default();
        self.cigar_text.take();
    }
    // Equivalence: EQH-DUPLICATE-SORT
    pub(super) fn has_decoded_cigar(&self) -> bool {
        self.cigar.get().is_some()
    }

    fn shouldValidateCigar(&self) -> bool {
        self.header.is_some()
            && self.stringency != ValidationStringency::SILENT
            && !self.getReadUnmappedFlag()
    }
    /// Preserve lazy decoding. A strict validation failure still caches
    /// the decoded CIGAR, as in the original record.
    pub fn getCigarOrNull(&self) -> RecordResult<Option<&Cigar>> {
        if let Some(cigar) = self.cigar.get() {
            return Ok(Some(cigar));
        }
        // Decoding failures leave the wire data available for another
        // attempt. Validation starts after the decoded CIGAR is installed.
        let decoded = if let Some(words) = self.wireCigarWords()? {
            let wire = super::BinaryCigarCodec::decodeBytes(words)
                .map_err(RecordError::IllegalArgument)?;
            if words.len() == 8 && super::BAMRecord::isSentinelCigar(&wire, self.getReadLength()) {
                match self.expandCG(&wire) {
                    Ok(Some(long)) => long,
                    Ok(None) => wire,
                    Err(error) => {
                        // HTSJDK installs the sentinel before extracting CG.
                        // Extraction failures are reported once. A retry
                        // returns the sentinel with the original tags intact.
                        if self.cigar.set(wire).is_ok() {
                            return Err(error);
                        }
                        return Ok(self.cigar.get());
                    }
                }
            } else {
                wire
            }
        } else if let Some(text) = self.cigar_text.get() {
            Self::decode_cigar_text(text)?
        } else {
            return Ok(None);
        };
        if self.cigar.set(decoded).is_ok() && self.shouldValidateCigar() {
            self.report_cigar(self.tryGetReadName()?)?;
        }
        Ok(self.cigar.get())
    }
    fn decode_cigar_text(text: &str) -> RecordResult<Cigar> {
        TextCigarCodec::decode(text).map_err(|msg| {
            if msg.starts_with("Index ") {
                RecordError::Index(msg)
            } else {
                RecordError::IllegalArgument(msg)
            }
        })
    }
    /// Decode a CIGAR that was set as a text, without the validation that follows. It tells
    /// whether that is due now, by a call of `report_cigar`.
    pub(super) fn decode_new_cigar(&self) -> RecordResult<bool> {
        match (self.cigar.get(), self.cigar_text.get()) {
            (None, Some(text)) => {
                let new = self.cigar.set(Self::decode_cigar_text(text)?).is_ok();
                Ok(new && self.shouldValidateCigar())
            }
            _ => Ok(false),
        }
    }
    /// Validate a CIGAR that has just been decoded, and fail or write messages as the
    /// stringency says.
    pub(super) fn report_cigar(&self, name: Option<&str>) -> RecordResult<()> {
        for error in self
            .cigar_errors(self.getCigar()?, name, -1)?
            .into_iter()
            .flatten()
        {
            if self.stringency == ValidationStringency::STRICT {
                return Err(RecordError::Format(format!(
                    "SAM validation error: {error}"
                )));
            }
            crate::err_println!("Ignoring SAM validation error: {error}");
        }
        Ok(())
    }
    // Equivalence: EQH-CRAM-PIECES
    /// Inspect the span without installing a lazy CIGAR or moving its validation
    /// ahead of other fields. A long CIGAR can require tag decoding.
    pub(crate) fn reference_span(&self) -> Option<i32> {
        if self.getReadUnmappedFlag() {
            return Some(0);
        }
        let decoded;
        let cigar = if let Some(cigar) = self.cigar.get() {
            cigar
        } else if let Some(words) = self.wireCigarWords().ok()? {
            decoded = super::BinaryCigarCodec::decodeBytes(words).ok()?;
            if words.len() == 8 && super::BAMRecord::isSentinelCigar(&decoded, self.getReadLength())
            {
                return None;
            }
            &decoded
        } else {
            decoded = Self::decode_cigar_text(self.cigar_text.get()?).ok()?;
            &decoded
        };
        cigar
            .getCigarElements()
            .iter()
            .filter(|e| e.getOperator().consumesReferenceBases())
            .try_fold(0i32, |n, e| {
                n.checked_add(e.getLength()).filter(|&next| next >= n)
            })
    }
    pub fn getCigar(&self) -> RecordResult<&Cigar> {
        self.getCigarOrNull()?
            .ok_or_else(|| RecordError::NullPointer("CIGAR is null".into()))
    }
    pub fn getCigarLength(&self) -> RecordResult<i32> {
        if let Some(count) = self.bam_cigar_count {
            return Ok(count);
        }
        Ok(self.getCigar()?.numCigarElements())
    }
    pub fn getAlignmentBlocks(&self) -> RecordResult<&[AlignmentBlock]> {
        if let Some(blocks) = self.blocks.get() {
            return Ok(blocks);
        }
        // Decode before acquiring the blocks lock. Validation during decoding
        // can call this method recursively on the already decoded CIGAR.
        let cigar = self.getCigarOrNull()?;
        Ok(self.blocks.get_or_init(|| {
            let mut blocks = Vec::new();
            let mut read = 1_i32;
            let mut reference = self.start;
            if let Some(cigar) = cigar {
                for e in cigar.getCigarElements() {
                    let op = e.getOperator();
                    let length = e.getLength();
                    if op.isAlignment() {
                        blocks.push(AlignmentBlock::new(read, reference, length));
                    }
                    if op.consumesReadBases() {
                        read = read.wrapping_add(length);
                    }
                    if op.consumesReferenceBases() {
                        reference = reference.wrapping_add(length);
                    }
                }
            }
            blocks
        }))
    }
    pub fn validateCigar(
        &self,
        recordNumber: i64,
    ) -> RecordResult<Option<Vec<SAMValidationError>>> {
        if !self.shouldValidateCigar() {
            return Ok(None);
        }
        match self.getCigar() {
            Ok(cigar) => self.cigar_errors(cigar, self.tryGetReadName()?, recordNumber),
            Err(RecordError::IllegalArgument(msg)) => {
                Ok(Some(vec![SAMValidationError::withRecordNumber(
                    SAMValidationErrorType::INVALID_CIGAR,
                    Some(&msg),
                    self.tryGetReadName()?,
                    recordNumber,
                )]))
            }
            // Without a CIGAR, the name is read before the CIGAR is used.
            Err(error @ RecordError::NullPointer(_)) => self.tryGetReadName().and(Err(error)),
            Err(error) => Err(error),
        }
    }
    fn cigar_errors(
        &self,
        cigar: &Cigar,
        name: Option<&str>,
        recordNumber: i64,
    ) -> RecordResult<Option<Vec<SAMValidationError>>> {
        let index = self.getReferenceIndex()?;
        let blocks = self.getAlignmentBlocks()?;
        let mut errors = cigar.isValid(name, recordNumber);
        if let Some(seq) = self.getHeader().and_then(|h| h.getSequenceByIndex(index)) {
            if blocks.iter().any(|b| {
                b.getReferenceStart()
                    .wrapping_add(b.getLength())
                    .wrapping_sub(1)
                    > seq.getSequenceLength()
            }) {
                errors
                    .get_or_insert_with(Vec::new)
                    .push(SAMValidationError::withRecordNumber(
                        SAMValidationErrorType::CIGAR_MAPS_OFF_REFERENCE,
                        Some("Read CIGAR M operator maps off end of reference"),
                        name,
                        recordNumber,
                    ));
            }
        }
        Ok(errors)
    }

    pub fn getReferencePositionAtReadPosition(&self, pos: i32) -> RecordResult<i32> {
        if pos == 0 {
            return Ok(0);
        }
        for b in self.getAlignmentBlocks()? {
            let start = b.getReadStart();
            if start.wrapping_add(b.getLength()).wrapping_sub(1) < pos {
                continue;
            }
            if pos < start {
                return Ok(0);
            }
            return Ok(b.getReferenceStart().wrapping_add(pos).wrapping_sub(start));
        }
        Ok(0)
    }
    pub fn getReadPositionAtReferencePosition(&self, pos: i32) -> RecordResult<i32> {
        self.getReadPositionAtReferencePositionWithDeletion(pos, false)
    }
    pub fn getReadPositionAtReferencePositionWithDeletion(
        &self,
        pos: i32,
        returnLastBaseIfDeleted: bool,
    ) -> RecordResult<i32> {
        if pos <= 0 {
            return Ok(0);
        }
        let mut last = 0;
        for b in self.getAlignmentBlocks()? {
            let start = b.getReferenceStart();
            if start.wrapping_add(b.getLength()).wrapping_sub(1) >= pos {
                if pos < start {
                    return Ok(if returnLastBaseIfDeleted { last } else { 0 });
                }
                return Ok(pos.wrapping_sub(start).wrapping_add(b.getReadStart()));
            }
            last = b.getReadStart().wrapping_add(b.getLength()).wrapping_sub(1);
        }
        Ok(0)
    }
    pub fn computeIndexingBin(&self) -> RecordResult<i32> {
        Self::alignmentBin(self.start, self.getAlignmentEnd()?)
    }
    pub(super) fn alignmentBin(start: i32, mut end: i32) -> RecordResult<i32> {
        let start = start.wrapping_sub(1);
        if end <= 0 {
            end = start.wrapping_add(1);
        }
        if start > GenomicIndexUtil::BIN_GENOMIC_SPAN || end > GenomicIndexUtil::BIN_GENOMIC_SPAN {
            return Err(RecordError::IllegalState(
                "Read position too high for BAI bin indexing.".into(),
            ));
        }
        Ok(GenomicIndexUtil::regionToBin(start, end) & 0xffff)
    }
    #[deprecated(note = "Use computeIndexingBin")]
    pub fn computeIndexingBinIfAbsent(&self, alignment: &SAMRecord) -> RecordResult<i32> {
        alignment.computeIndexingBin()
    }
}

impl SAMRecord {
    pub fn getSAMString(&self) -> RecordResult<String> {
        let mut line = Vec::with_capacity(512);
        self.appendSAMString(&mut line)?;
        Ok(String::from_utf8(line).expect("text of a record"))
    }
    /// Append what `getSAMString` returns, in UTF-8. After an error `line` ends with the
    /// fields before the one that failed.
    pub fn appendSAMString(&self, line: &mut Vec<u8>) -> RecordResult<()> {
        // StringBuilder appends "null" for an absent string.
        self.append_line(line, Some("null"), false, |line| {
            StringUtil::append_number(line, self.flags.into());
            Ok(())
        })
    }
    /// Write what `getSAMString` returns into the memory of `line`, whose content is lost.
    #[doc(hidden)]
    pub fn into_sam_string_buffer(self, line: String) -> RecordResult<String> {
        let mut line = line.into_bytes();
        line.clear();
        self.appendSAMString(&mut line)?;
        Ok(String::from_utf8(line).expect("text of a record"))
    }

    /// Write the line of a record that is not needed any more. No part of it is written if a
    /// field fails. The string is memory for the next call, not the text of the line.
    #[doc(hidden)]
    pub fn write_final_sam_line<W: std::io::Write>(
        self,
        line: String,
        writer: &mut super::util::AsciiWriter<W>,
    ) -> RecordResult<std::io::Result<String>> {
        let mut text = self.into_sam_string_buffer(line)?;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        Ok(writer.writeString(&text).map(|()| text))
    }
    // Equivalence: EQH-RECORD-TEXT
    /// The fields of a line in their order. Without a text for `null`, an absent string is the
    /// error of a writer. With `low_bytes`, half of a surrogate pair in a tag becomes the
    /// character of its low byte, which is all that a writer of bytes keeps of it.
    pub(super) fn append_line<E: From<RecordError>>(
        &self,
        line: &mut Vec<u8>,
        null: Option<&str>,
        low_bytes: bool,
        flags: impl FnOnce(&mut Vec<u8>) -> Result<(), E>,
    ) -> Result<(), E> {
        let or_null = |text: Option<&'_ str>, line: &mut Vec<u8>| match text.or(null) {
            Some(text) => {
                line.extend_from_slice(text.as_bytes());
                Ok(())
            }
            None => Err(RecordError::NullPointer(
                "Cannot invoke \"String.length()\" because \"str\" is null".into(),
            )),
        };
        or_null(self.tryGetReadName()?, line)?;
        line.push(b'\t');
        flags(line)?;
        line.push(b'\t');
        line.extend_from_slice(self.getReferenceName().as_bytes());
        line.push(b'\t');
        StringUtil::append_number(line, self.start.into());
        line.push(b'\t');
        StringUtil::append_number(line, self.mapq.into());
        line.push(b'\t');
        match self.cigar_text.get() {
            Some(text) => line.extend_from_slice(text.as_bytes()),
            None => match self.getCigarOrNull()? {
                Some(cigar) => TextCigarCodec::append(line, cigar),
                None => or_null(None, line)?,
            },
        }
        line.push(b'\t');
        let mate = self.getMateReferenceName();
        let same = mate == self.getReferenceName() && mate != Self::NO_ALIGNMENT_REFERENCE_NAME;
        line.extend_from_slice(if same { b"=" } else { mate.as_bytes() });
        line.push(b'\t');
        StringUtil::append_number(line, self.mate_start.into());
        line.push(b'\t');
        StringUtil::append_number(line, self.insert_size.into());
        line.push(b'\t');
        match self.getReadBases() {
            Some(bases) if !bases.is_empty() && bases.is_ascii() => line.extend_from_slice(bases),
            _ => line.extend_from_slice(self.getReadString()?.as_bytes()),
        }
        line.push(b'\t');
        match self.getBaseQualities() {
            Some(scores) if !scores.is_empty() && scores.iter().all(|&q| q <= 93) => {
                line.extend(scores.iter().map(|&q| q + 33));
            }
            _ => or_null(self.getBaseQualityString()?.as_deref(), line)?,
        }
        Ok(self.append_tags(line, low_bytes)?)
    }
    // Equivalence: EQH-RECORD-TEXT
    fn append_tags(&self, line: &mut Vec<u8>, low_bytes: bool) -> RecordResult<()> {
        self.prepareLookup()?;
        let tags = self.attributes.deferred.as_deref();
        if let Some((index, bytes)) = tags.and_then(DeferredTags::packed) {
            if index.append_text(bytes, line) {
                return Ok(());
            }
        }
        let codec = TextTagCodec::new();
        for node in self
            .tryGetBinaryAttributes()?
            .into_iter()
            .flat_map(Node::iter)
        {
            line.push(b'\t');
            let name = SAMTag::makeStringTag(node.tag()).map_err(Error::Index)?;
            let low = match node.value() {
                Value::Character(c) if low_bytes => Some(Value::Character(c & 0xff)),
                _ => None,
            };
            codec
                .append(
                    line,
                    name,
                    low.as_ref().unwrap_or(node.value()),
                    node.isUnsignedArray(),
                )
                .map_err(RecordError::IllegalArgument)?;
        }
        Ok(())
    }
    pub fn toString(&self) -> RecordResult<String> {
        self.getSAMString()
    }

    pub fn deepCopy(&self) -> RecordResult<Self> {
        let mut copy = Self::new(self.header.clone());
        copy.name = self.tryGetReadName()?.map(Box::from);
        let mut bases = self
            .tryGetReadBases()?
            .ok_or_else(|| {
                RecordError::NullPointer(
                    "Cannot read the array length because \"original\" is null".into(),
                )
            })?
            .to_vec();
        // Arrays.copyOf uses the cached BAM read length, which can differ
        // from the current array after the '*' sentinel assignment.
        if let Some(length) = self.bam_read_length.and_then(|n| usize::try_from(n).ok()) {
            bases.resize(length, 0);
        }
        copy.setReadBasesArray(bases);
        copy.setBaseQualitiesArray(
            self.tryGetBaseQualities()?
                .ok_or_else(|| {
                    RecordError::NullPointer(
                        "Cannot read the array length because \"baseQualities\" is null".into(),
                    )
                })?
                .to_vec(),
        );
        copy.setReferenceName(self.getReferenceName())?;
        copy.setMateReferenceName(self.getMateReferenceName())?;
        copy.reference.index = self.reference.index.clone();
        copy.mate.index = self.mate.index.clone();
        copy.start = self.start;
        copy.mapq = self.mapq;
        copy.setCigarString(self.tryGetCigarString()?);
        copy.flags = self.flags;
        copy.mate_start = self.mate_start;
        copy.insert_size = self.insert_size;
        copy.stringency = self.stringency;
        copy.attributes = SAMRecordAttributes::fromBinaryAttributes(
            self.tryGetBinaryAttributes()?.map(Node::deepCopy),
        );
        Ok(copy)
    }

    pub fn eagerDecode(&self) -> RecordResult<()> {
        let _ = self.tryGetReadName()?;
        self.getCigarOrNull()?;
        self.getCigarString();
        if let Some(raw) = &self.retained_bam {
            let _ = self.tryGetReadBases()?;
            let _ = self.tryGetBaseQualities()?;
            self.tryGetBinaryAttributes()?;
            let _ = raw.eager.set(());
        }
        Ok(())
    }
    // Equivalence: EQH-DEFERRED-FIELDS
    /// Fail as `eagerDecode` does, for a caller that needs no more than the failure. Tags that
    /// are complete in their encoded form stay as they are.
    pub fn check_fields(&self) -> RecordResult<()> {
        self.tryGetReadName()?;
        self.getCigarOrNull()?;
        self.tryGetReadBases()?;
        self.tryGetBaseQualities()?;
        let complete = self.attributes.deferred.as_deref().is_some_and(|tags| {
            let bytes = usize::try_from(tags.offset)
                .ok()
                .and_then(|at| tags.original.bytes.get(at..));
            tags.decoded.get().is_none()
                && bytes.is_some_and(|bytes| super::BinaryTagCodec::complete_tags(bytes, true))
        });
        if !complete {
            self.tryGetBinaryAttributes()?;
        }
        Ok(())
    }
    /// Record equality deliberately excludes header, source and validation policy.
    pub fn equals(&self, other: &Self) -> RecordResult<bool> {
        if std::ptr::eq(self, other) {
            return Ok(true);
        }
        if self.start != other.start
            || self.flags != other.flags
            || self.insert_size != other.insert_size
            || self.mapq != other.mapq
            || self.mate_start != other.mate_start
            || self.reference.index != other.reference.index
            || self.mate.index != other.mate.index
        {
            return Ok(false);
        }
        self.eagerDecode()?;
        other.eagerDecode()?;
        Ok(self.getReadName() == other.getReadName()
            && self.attributes == other.attributes
            && self.getBaseQualities() == other.getBaseQualities()
            && self.cigar == other.cigar
            && self.mate.name == other.mate.name
            && self.getReadBases() == other.getReadBases()
            && self.reference.name == other.reference.name)
    }
    // Equivalence: EQH-RECORD-HASH
    pub fn hashCode(&self) -> RecordResult<i32> {
        use super::util::TupleElement;
        fn byte_hash(bytes: Option<&[u8]>) -> i32 {
            bytes.map_or(0, |b| {
                b.iter().fold(1_i32, |h, &v| {
                    h.wrapping_mul(31).wrapping_add(i32::from(v as i8))
                })
            })
        }
        self.eagerDecode()?;
        let initial = self.getReadName().map_or(0, TupleElement::javaHashCode);
        Ok([
            byte_hash(self.getReadBases()),
            byte_hash(self.getBaseQualities()),
            self.reference.name.javaHashCode(),
            self.start,
            self.mapq,
            self.getCigarString().map_or(0, TupleElement::javaHashCode),
            self.flags,
            self.mate.name.javaHashCode(),
            self.mate_start,
            self.insert_size,
            self.tryGetBinaryAttributes()?.map_or(0, Node::hashCode),
            self.reference.index.get().copied().unwrap_or(0),
            self.mate.index.get().copied().unwrap_or(0),
        ]
        .into_iter()
        .fold(initial, |h, v| h.wrapping_mul(31).wrapping_add(v)))
    }
}

// Store each key type in a separate map. This supports heterogeneous keys
// while preserving the Eq and Hash semantics of each native key type.
type TransientValue = Arc<dyn Any + Send + Sync>;
// DuplicateScoringStrategy used a private, single-valued key. Keep its
// score in the same shared cache as external transient attributes, without
// allocating two hash tables, a boxed inner table and an Arc per score.
#[derive(Default, Debug)]
struct TransientCache {
    // Unlike the other attributes, these keys are installed only once.
    duplicate_keys: OnceLock<[Option<i32>; 3]>,
    mutable: Mutex<MutableAttributes>,
}
#[derive(Default, Debug)]
struct MutableAttributes {
    duplicate_score: Option<i16>,
    attributes: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}
type TransientMap<K> = HashMap<K, Option<TransientValue>>;

impl SAMRecord {
    pub(super) fn duplicate_score(&self) -> Option<i16> {
        self.transient
            .get()?
            .mutable
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .duplicate_score
    }

    pub(super) fn set_duplicate_score(&self, score: i16) {
        self.transient
            .get_or_init(Default::default)
            .mutable
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .duplicate_score = Some(score);
    }

    // Equivalence: EQH-DUPLICATE-KEYS
    pub(super) fn duplicate_keys(&self) -> Option<[Option<i32>; 3]> {
        self.transient.get()?.duplicate_keys.get().copied()
    }

    // Equivalence: EQH-DUPLICATE-KEYS
    /// The first comparison can leave a partial set of keys. Only that
    /// comparison reports the original error, later ones see the prefix.
    pub(super) fn init_duplicate_keys(
        &self,
        library: i16,
        fill: impl FnOnce(&mut [Option<i32>; 3]) -> RecordResult<()>,
    ) -> RecordResult<[Option<i32>; 3]> {
        let cache = self.transient.get_or_init(Default::default);
        let mut result = Ok(());
        let keys = cache.duplicate_keys.get_or_init(|| {
            let mut keys = [Some(i32::from(library)), None, None];
            result = fill(&mut keys);
            keys
        });
        result.map(|()| *keys)
    }

    /// Return a shared handle to the cached object. Use Arc::downcast to
    /// recover its type. Use the same Rust key type for every operation.
    pub fn getTransientAttribute<K: Eq + Hash + Send + Sync + 'static>(
        &self,
        key: K,
    ) -> Option<TransientValue> {
        let cache = self
            .transient
            .get()?
            .mutable
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let map = cache
            .attributes
            .get(&TypeId::of::<K>())?
            .downcast_ref::<TransientMap<K>>()?;
        map.get(&key)?.clone()
    }
    /// Return the previous value. A None value represents Java null. The
    /// unit value () can be used for the single null key. As in HTSJDK, a
    /// shallow clone shares a cache only if it existed at the time of cloning.
    pub fn setTransientAttribute<K: Eq + Hash + Send + Sync + 'static>(
        &self,
        key: K,
        value: Option<TransientValue>,
    ) -> Option<TransientValue> {
        let mut cache = self
            .transient
            .get_or_init(Default::default)
            .mutable
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let map = cache
            .attributes
            .entry(TypeId::of::<K>())
            .or_insert_with(|| Box::new(TransientMap::<K>::new()))
            .downcast_mut::<TransientMap<K>>()?;
        map.insert(key, value).flatten()
    }
    pub fn removeTransientAttribute<K: Eq + Hash + Send + Sync + 'static>(
        &self,
        key: K,
    ) -> Option<TransientValue> {
        let mut cache = self
            .transient
            .get()?
            .mutable
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let map = cache
            .attributes
            .get_mut(&TypeId::of::<K>())?
            .downcast_mut::<TransientMap<K>>()?;
        map.remove(&key).flatten()
    }
}

impl Reference {
    fn has_name(&self) -> bool {
        self.index
            .get()
            .is_some_and(|&i| i != SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX)
            || self.name.as_ref() != SAMRecord::NO_ALIGNMENT_REFERENCE_NAME
    }
}

/// Validation visits fields in SAMRecord.isValid order. BAM supplies its
/// declared lengths and decodes variable data only at the corresponding
/// getter. In particular, a strict flag diagnostic can precede tag decoding.
pub(super) trait ValidationInput {
    type Error: From<SAMRecordError>;

    fn fields(&self) -> &SAMRecord;
    fn diagnosticReadName(&mut self) -> Result<Option<&str>, Self::Error>;
    fn cigarLength(&self) -> Result<i32, Self::Error>;
    fn readGroup(&mut self) -> Result<(&SAMRecord, Option<&str>), Self::Error>;
    fn readLength(&self) -> i32;
    fn qualities(&mut self) -> Result<Option<&[u8]>, Self::Error>;
    fn cigarReadLength(&mut self) -> Result<i32, Self::Error>;
    /// The number of qualities and the read length of the CIGAR, as far as they are known without
    /// decoding them. A known CIGAR is valid. It is asked for once, after the position is valid.
    fn checkedLengths(&mut self) -> (Option<i32>, Option<i32>) {
        (None, None)
    }
}

impl ValidationInput for &SAMRecord {
    type Error = SAMRecordError;

    fn fields(&self) -> &SAMRecord {
        self
    }
    fn diagnosticReadName(&mut self) -> RecordResult<Option<&str>> {
        self.tryGetReadName()
    }
    fn cigarLength(&self) -> RecordResult<i32> {
        self.getCigarLength()
    }
    fn readGroup(&mut self) -> RecordResult<(&SAMRecord, Option<&str>)> {
        Ok((self, self.castString(SAMTag::RG)?))
    }
    fn readLength(&self) -> i32 {
        self.getReadLength()
    }
    fn qualities(&mut self) -> RecordResult<Option<&[u8]>> {
        self.tryGetBaseQualities()
    }
    fn cigarReadLength(&mut self) -> RecordResult<i32> {
        Ok(self.getCigar()?.getReadLength())
    }
}

impl SAMRecord {
    fn validatePosition<I: ValidationInput>(
        input: &mut I,
        mate: bool,
        firstOnly: bool,
        errors: &mut Vec<SAMValidationError>,
    ) -> Result<(), I::Error> {
        use SAMValidationErrorType::{INVALID_ALIGNMENT_START, INVALID_REFERENCE_INDEX};
        macro_rules! report {
            ($kind:ident, $message:expr) => {{
                let message = $message;
                let name = input.diagnosticReadName()?;
                if mate {
                    errors.push(SAMValidationError::new(
                        $kind,
                        Some(&format!("Mate {message}")),
                        name,
                    ));
                } else {
                    errors.push(SAMValidationError::new($kind, Some(message), name));
                }
            }};
        }
        let record = input.fields();
        let (reference, start) = if mate {
            (&record.mate, record.mate_start)
        } else {
            (&record.reference, record.start)
        };
        if !reference.has_name() {
            if start != 0 {
                report!(
                    INVALID_ALIGNMENT_START,
                    "Alignment start should be 0 because reference name = *."
                );
            }
            return Ok(());
        }
        if start == 0 {
            report!(
                INVALID_ALIGNMENT_START,
                "Alignment start should != 0 because reference name != *."
            );
            if firstOnly {
                return Ok(());
            }
        }
        let record = input.fields();
        let Some(header) = record
            .getHeader()
            .filter(|h| !h.getSequenceDictionary().isEmpty())
        else {
            return Ok(());
        };
        // Do not force a lazy index lookup. The original distinguishes a
        // missing cached index from an already resolved index of -1.
        let reference = if mate {
            &record.mate
        } else {
            &record.reference
        };
        let seq = match reference.index.get() {
            Some(&index) => header.getSequenceByIndex(index),
            None => header.getSequence(reference.name.as_ref()),
        };
        match seq {
            None => report!(
                INVALID_REFERENCE_INDEX,
                "Reference sequence not found in sequence dictionary."
            ),
            Some(s) if start > s.getSequenceLength() => report!(
                INVALID_ALIGNMENT_START,
                &format!(
                    "Alignment start ({start}) must be <= reference sequence length ({}) on reference {}",
                    s.getSequenceLength(), s.getSequenceName().unwrap_or("null")
                )
            ),
            Some(_) => (),
        }
        Ok(())
    }

    /// Return None if the record is valid, or diagnostics in HTSJDK order.
    /// Invalid values that prevent validation itself return a typed error.
    pub fn isValid(&self) -> RecordResult<Option<Vec<SAMValidationError>>> {
        self.isValidFirstOnly(false)
    }

    pub fn isValidFirstOnly(
        &self,
        firstOnly: bool,
    ) -> RecordResult<Option<Vec<SAMValidationError>>> {
        let mut input = self;
        Self::validateFields(&mut input, firstOnly)
    }

    // In line in the loop of the iterator, although SparseBamQuery calls it too: see `decode_fields`.
    #[inline(always)]
    pub(super) fn validateFields<I: ValidationInput>(
        input: &mut I,
        firstOnly: bool,
    ) -> Result<Option<Vec<SAMValidationError>>, I::Error> {
        use SAMValidationErrorType::*;
        let mut errors = Vec::new();
        macro_rules! report {
            ($kind:ident,$message:expr) => {{
                errors.push(SAMValidationError::new(
                    $kind,
                    Some($message),
                    input.diagnosticReadName()?,
                ));
                if firstOnly {
                    return Ok(Some(errors));
                }
            }};
        }
        if !input.fields().getReadPairedFlag() {
            // Public mate flag getters intentionally reject unpaired reads.
            for (flag, kind, msg) in [
                (
                    SAMFlag::PROPER_PAIR,
                    INVALID_FLAG_PROPER_PAIR,
                    "Proper pair flag should not be set for unpaired read.",
                ),
                (
                    SAMFlag::MATE_UNMAPPED,
                    INVALID_FLAG_MATE_UNMAPPED,
                    "Mate unmapped flag should not be set for unpaired read.",
                ),
                (
                    SAMFlag::MATE_REVERSE_STRAND,
                    INVALID_FLAG_MATE_NEG_STRAND,
                    "Mate negative strand flag should not be set for unpaired read.",
                ),
                (
                    SAMFlag::FIRST_OF_PAIR,
                    INVALID_FLAG_FIRST_OF_PAIR,
                    "First of pair flag should not be set for unpaired read.",
                ),
                (
                    SAMFlag::SECOND_OF_PAIR,
                    INVALID_FLAG_SECOND_OF_PAIR,
                    "Second of pair flag should not be set for unpaired read.",
                ),
            ] {
                if flag.isSet(input.fields().flags) {
                    report!(kind, msg);
                }
            }
            if input.fields().header.is_some()
                && input.fields().getMateReferenceIndex()? != Self::NO_ALIGNMENT_REFERENCE_INDEX
            {
                report!(
                    INVALID_MATE_REF_INDEX,
                    "MRNM should not be set for unpaired read."
                );
            }
            if input.fields().getMateReferenceName() != Self::NO_ALIGNMENT_REFERENCE_NAME {
                report!(
                    INVALID_UNPAIRED_MATE_REFERENCE,
                    &format!(
                        "Unpaired read mate reference is {} not * for unpaired read",
                        input.fields().getMateReferenceName()
                    )
                );
            }
        } else {
            Self::validatePosition(input, true, firstOnly, &mut errors)?;
            if firstOnly && !errors.is_empty() {
                return Ok(Some(errors));
            }
            if !input.fields().mate.has_name() && !input.fields().getMateUnmappedFlag()? {
                report!(
                    INVALID_FLAG_MATE_UNMAPPED,
                    "Mapped mate should have mate reference name"
                );
            }
            if !input.fields().getFirstOfPairFlag()? && !input.fields().getSecondOfPairFlag()? {
                report!(
                    PAIRED_READ_NOT_MARKED_AS_FIRST_OR_SECOND,
                    "Paired read should be marked as first of pair or second of pair."
                );
            }
        }
        if input.fields().insert_size < -Self::MAX_INSERT_SIZE {
            report!(INVALID_INSERT_SIZE, "Insert size out of range");
        }
        if input.fields().getReadUnmappedFlag() {
            if input.fields().isSecondaryAlignment() {
                report!(
                    INVALID_FLAG_NOT_PRIM_ALIGNMENT,
                    "Secondary alignment flag should not be set for unmapped read."
                );
            }
            if input.fields().getSupplementaryAlignmentFlag() {
                report!(
                    INVALID_FLAG_SUPPLEMENTARY_ALIGNMENT,
                    "Supplementary alignment flag should not be set for unmapped read."
                );
            }
            if input.fields().mapq != 0 {
                report!(
                    INVALID_MAPPING_QUALITY,
                    "MAPQ should be 0 for unmapped read."
                );
            }
        } else {
            if input.fields().mapq >= 256 {
                report!(INVALID_MAPPING_QUALITY, "MAPQ should be < 256.");
            }
            if input.cigarLength()? == 0 {
                report!(
                    INVALID_CIGAR,
                    "CIGAR should have > zero elements for mapped read."
                );
            }
            if input
                .fields()
                .getHeader()
                .is_some_and(|h| h.getSequenceDictionary().isEmpty())
            {
                report!(MISSING_SEQUENCE_DICTIONARY, "Empty sequence dictionary.");
            }
            if !input.fields().reference.has_name() {
                report!(
                    INVALID_FLAG_READ_UNMAPPED,
                    "Mapped read should have valid reference name"
                );
            }
        }
        // A packed BAM can answer this at the same point without a list.
        // The skim proves full decode and the RG cast succeed. Any other
        // block takes both operations here, before position and qualities.
        if let (record, Some(rg)) = input.readGroup()? {
            if record
                .getHeader()
                .is_some_and(|h| h.getReadGroup(rg).is_none())
            {
                report!(
                    READ_GROUP_NOT_FOUND,
                    &format!("RG ID on SAMRecord not found in header: {rg}")
                );
            }
        }
        // Unlike the mate check, the primary reference helper runs all its
        // checks even in first-only mode and may contribute two diagnostics.
        Self::validatePosition(input, false, false, &mut errors)?;
        if firstOnly && !errors.is_empty() {
            return Ok(Some(errors));
        }
        let read_len = input.readLength();
        let (known_quals, known_cigar) = input.checkedLengths();
        let qual_len = match known_quals {
            Some(length) => length,
            None => input.qualities()?.ok_or_else(||RecordError::NullPointer(
                "Cannot read the array length because the return value of \"htsjdk.samtools.SAMRecord.getBaseQualities()\" is null".into()))?.len() as i32,
        };
        if read_len != qual_len && qual_len != 0 {
            report!(
                MISMATCH_READ_LENGTH_AND_QUALS_LENGTH,
                "Read length does not match quals length"
            );
        }
        if input.fields().getMateReferenceName() == Self::NO_ALIGNMENT_REFERENCE_NAME
            && input.fields().mate_start != Self::NO_ALIGNMENT_START
        {
            // The original diagnostic reports the primary start.
            report!(
                INVALID_UNALIGNED_MATE_START,
                &format!(
                    "The unaligned mate start position is {}, should be 0",
                    input.fields().start
                )
            );
        }
        if read_len != 0 {
            let cigar_len = match known_cigar {
                Some(length) => length,
                None => input.cigarReadLength()?,
            };
            if cigar_len != 0 && cigar_len != read_len {
                report!(
                    MISMATCH_CIGAR_SEQ_LENGTH,
                    &format!(
                        "CIGAR covers {cigar_len} bases but the sequence is {read_len} read bases "
                    )
                );
            }
        }
        if qual_len != 0 && read_len != qual_len {
            report!(
                MISMATCH_SEQ_QUAL_LENGTH,
                &format!("Read length is  {read_len} bases but have {qual_len} qualities ")
            );
        }
        Ok((!errors.is_empty()).then_some(errors))
    }
}

// SequenceUtil complements only these eight bytes. Ambiguity codes and
// non-base characters are reversed without substitution.
fn complement(base: u8) -> u8 {
    match base {
        b'A' => b'T',
        b'C' => b'G',
        b'G' => b'C',
        b'T' => b'A',
        b'a' => b't',
        b'c' => b'g',
        b'g' => b'c',
        b't' => b'a',
        b => b,
    }
}
fn reverse_complement(bases: &mut [u8]) {
    bases.reverse();
    for base in bases {
        *base = complement(*base);
    }
}

/// In-place reversal must also affect any handles held by other records.
/// The tag array has a fixed length, so its indices remain valid throughout.
fn reverse_tag_array<T: Copy>(
    data: &SAMTagArray<T>,
    inplace: bool,
    transform: impl Fn(T) -> T,
) -> RecordResult<SAMTagArray<T>> {
    if !inplace {
        return Ok(data
            .read(|array| {
                array
                    .iter()
                    .rev()
                    .copied()
                    .map(transform)
                    .collect::<Vec<_>>()
            })
            .into());
    }
    let len = data.len();
    for lo in 0..len / 2 {
        let hi = len - 1 - lo;
        let (a, b) = data.read(|array| (array[lo], array[hi]));
        data.set(lo, transform(b)).map_err(RecordError::Index)?;
        data.set(hi, transform(a)).map_err(RecordError::Index)?;
    }
    if len % 2 == 1 {
        let mid = len / 2;
        let value = data.read(|array| array[mid]);
        data.set(mid, transform(value))
            .map_err(RecordError::Index)?;
    }
    Ok(data.clone())
}

fn unsupported_tag(value: &Value, revcomp: bool) -> SAMRecordError {
    let action = if revcomp {
        "reverse complement"
    } else {
        "reverse"
    };
    let text = match value {
        Value::Character(ch) => char::from_u32(u32::from(*ch)).unwrap_or('?').to_string(),
        Value::Float(_) => TextTagCodec::new()
            .encode("", value)
            .ok()
            .and_then(|s| s.strip_prefix(":f:").map(str::to_owned))
            .unwrap_or_else(|| value.className().to_owned()),
        // Java prints a JVM-specific identity hash after the array class.
        // The native diagnostic uses the stable class name.
        _ => value
            .asInteger()
            .map_or_else(|| value.className().to_owned(), |n| n.to_string()),
    };
    RecordError::UnsupportedOperation(format!("Don't know how to {action}: {text}"))
}

impl SAMRecord {
    /// Reverse-complement the read and its standard tags, copying affected
    /// arrays to leave previously shared values unchanged.
    pub fn reverseComplement(&mut self) -> RecordResult<()> {
        self.reverseComplementInPlace(false)
    }

    /// With inplace enabled, change shared bases, qualities and array tags.
    /// The other mode assigns replacement buffers to this record only.
    pub fn reverseComplementInPlace(&mut self, inplace: bool) -> RecordResult<()> {
        self.reverseComplementWithTags(
            Some(Self::TAGS_TO_REVERSE_COMPLEMENT),
            Some(Self::TAGS_TO_REVERSE),
            inplace,
        )
    }

    /// Tag collections are processed in order, including repeated tags.
    /// As in HTSJDK, an unsupported tag leaves earlier mutations in effect.
    pub fn reverseComplementWithTags(
        &mut self,
        tagsToRevcomp: Option<&[&str]>,
        tagsToReverse: Option<&[&str]>,
        inplace: bool,
    ) -> RecordResult<()> {
        if inplace {
            // The error of a damaged record that is only decoded now.
            self.tryGetReadBases()?;
            let mut bases = self.getReadBasesMut().ok_or_else(|| {
                RecordError::NullPointer(
                    "Cannot read the array length because \"bases\" is null".into(),
                )
            })?;
            reverse_complement(&mut bases);
            drop(bases);
            // Java calls setReadBases even after modifying the same array.
            // Invalidate BAM's raw data and cached length before the next
            // operation, which can itself fail if qualities are null.
            self.invalidate_bam();
            self.bam_read_length = None;
            self.tryGetBaseQualities()?;
            let mut quals = self.getBaseQualitiesMut().ok_or_else(|| {
                RecordError::NullPointer(
                    "Cannot read the array length because \"array\" is null".into(),
                )
            })?;
            quals.reverse();
        } else {
            let mut bases=self.tryGetReadBases()?.ok_or_else(||RecordError::NullPointer(
                "Cannot invoke \"[B.clone()\" because the return value of \"htsjdk.samtools.SAMRecord.getReadBases()\" is null".into()))?.to_vec();
            reverse_complement(&mut bases);
            self.setReadBasesArray(bases);
            let mut quals=self.tryGetBaseQualities()?.ok_or_else(||RecordError::NullPointer(
                "Cannot invoke \"[B.clone()\" because the return value of \"htsjdk.samtools.SAMRecord.getBaseQualities()\" is null".into()))?.to_vec();
            quals.reverse();
            self.setBaseQualitiesArray(quals);
        }
        for &tag in tagsToRevcomp.unwrap_or_default() {
            let value = match self.getAttribute(tag)? {
                None => continue,
                Some(Value::ByteArray(a)) => {
                    Value::ByteArray(reverse_tag_array(a, inplace, complement)?)
                }
                Some(Value::String(s)) => {
                    let mut bytes = StringUtil::stringToBytes(s);
                    reverse_complement(&mut bytes);
                    Value::String(StringUtil::bytesToString(&bytes))
                }
                Some(v) => return Err(unsupported_tag(v, true)),
            };
            self.setAttribute(tag, value)?;
        }
        for &tag in tagsToReverse.unwrap_or_default() {
            use std::convert::identity;
            let value = match self.getAttribute(tag)? {
                None => continue,
                Some(Value::String(s)) => Value::String(StringUtil::reverseString(s)),
                Some(Value::ByteArray(a)) => {
                    Value::ByteArray(reverse_tag_array(a, inplace, identity)?)
                }
                Some(Value::ShortArray(a)) => {
                    Value::ShortArray(reverse_tag_array(a, inplace, identity)?)
                }
                Some(Value::IntArray(a)) => {
                    Value::IntArray(reverse_tag_array(a, inplace, identity)?)
                }
                Some(Value::FloatArray(a)) => {
                    Value::FloatArray(reverse_tag_array(a, inplace, identity)?)
                }
                Some(v) => return Err(unsupported_tag(v, false)),
            };
            self.setAttribute(tag, value)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod damaged_reversal_tests {
    use super::*;
    use crate::htsjdk::samtools::{fastq::FastqEncoder, BAMRecordCodec, SAMFileHeader};

    /// A record with four bases, whose field at this offset of the fixed part has another value.
    fn damaged(offset: usize, value: u8) -> SAMRecord {
        let header = std::sync::Arc::new(SAMFileHeader::new());
        let mut record = SAMRecord::new(Some(header.clone()));
        record.setReadName("r");
        record.setFlags(0x14);
        record.setReadBasesArray(b"ACGT".to_vec());
        record.setBaseQualitiesArray(vec![30; 4]);
        let mut bytes = Vec::new();
        BAMRecordCodec::new(header.clone())
            .encodeTo(&mut record, &mut bytes)
            .unwrap();
        bytes[4 + offset] = value;
        BAMRecordCodec::decode_spill(&mut &bytes[..], &header)
            .unwrap()
            .unwrap()
    }

    /// The length of the read is at 16, the length of the name at 8.
    #[test]
    fn the_error_of_a_damaged_record_is_that_of_its_getter() {
        for length in [200, 5] {
            for inplace in [true, false] {
                let mut record = damaged(16, length);
                let bases = record.tryGetReadBases().map(drop);
                let getter = bases.and_then(|()| record.tryGetBaseQualities().map(drop));
                let expected = getter.unwrap_err().to_string();
                let error = record.reverseComplementInPlace(inplace).unwrap_err();
                assert_eq!(error.to_string(), expected, "{length} {inplace}");
                assert!(!expected.contains("is null"));
            }
        }
        let record = damaged(8, 200);
        let expected = record.tryGetReadName().unwrap_err().to_string();
        let error = FastqEncoder::asFastqRecord(&record).unwrap_err();
        assert_eq!(error.to_string(), expected);
    }

    /// A wrong length of the name moves every later field.
    #[test]
    fn a_cram_record_reports_the_name_first() {
        use crate::htsjdk::samtools::cram::{
            common::CramVersions,
            structure::{CRAMCompressionRecord, CRAMEncodingStrategy},
        };
        for length in [200, 0] {
            let record = damaged(8, length);
            let expected = record.tryGetReadName().unwrap_err().to_string();
            assert_ne!(
                record
                    .tryGetReadBases()
                    .map(drop)
                    .map_err(|e| e.to_string()),
                Err(expected.clone())
            );
            let error = CRAMCompressionRecord::fromSAMRecord(
                &CramVersions::DEFAULT_CRAM_VERSION,
                &CRAMEncodingStrategy::new(),
                &record,
                None,
                0,
                &Default::default(),
            )
            .unwrap_err();
            assert_eq!(error.to_string(), expected, "{length}");
        }
    }
}

#[cfg(test)]
mod packed_edit_tests {
    use super::*;
    use crate::htsjdk::samtools::{util::SortingCollectionCodec, BAMRecordCodec, SAMFileHeader};

    const KEYS: [&str; 12] = [
        "RG", "PG", "NM", "MD", "AS", "MC", "MQ", "OQ", "UQ", "XA", "XB", "CG",
    ];

    struct Random(u32);
    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (self.0 >> 16) as usize % n
        }
        fn key(&mut self) -> &'static str {
            let keys = if self.below(30) == 0 { 12 } else { 11 };
            KEYS[self.below(keys)]
        }
        /// The tags of a record in a BAM file: any order, any width, seldom something
        /// that the packed form does not take.
        fn tags(&mut self) -> Vec<u8> {
            const VALUES: [&[u8]; 12] = [
                b"Zgroup\0",
                b"Z\0",
                b"c\x05",
                b"C\x05",
                b"C\xc8",
                b"s\x05\0",
                b"S\xff\xff",
                b"i\xff\xff\xff\xff",
                b"I\xff\xff\xff\xff",
                b"A+",
                b"f\0\0\x80\x3f",
                b"BS\x01\0\0\0\x01\x02",
            ];
            let mut tags = Vec::new();
            for _ in 0..self.below(9) {
                let values = if self.below(20) == 0 { 12 } else { 10 };
                let (key, value) = (self.key(), VALUES[self.below(values)]);
                tags.extend_from_slice(key.as_bytes());
                tags.extend_from_slice(if key == "RG" { b"Zid\0" } else { value });
            }
            tags
        }
        fn value(&mut self) -> Option<Value> {
            const NUMBERS: [i32; 14] = [
                0,
                5,
                -5,
                127,
                128,
                200,
                255,
                256,
                -128,
                -129,
                40_000,
                70_000,
                i32::MIN,
                i32::MAX,
            ];
            Some(match self.below(16) {
                0..=4 => return None,
                5..=9 => Value::Integer(NUMBERS[self.below(NUMBERS.len())]),
                10 => Value::from("other"),
                11 => Value::from(""),
                12 => Value::from("76M10S"),
                13 => [Value::Long(5), Value::Long(1 << 31), Value::Long(1 << 40)][self.below(3)]
                    .clone(),
                14 => [Value::Byte(-3), Value::Short(200), Value::Character(43)][self.below(3)]
                    .clone(),
                _ => [
                    Value::from("caf\u{e9}"),
                    Value::from("a\0b"),
                    Value::from(vec![1u8, 2]),
                ][self.below(3)]
                .clone(),
            })
        }
    }

    fn record(tags: &[u8], policy: ValidationStringency) -> SAMRecord {
        named_record("read", tags, policy)
    }

    fn named_record(name: &str, tags: &[u8], policy: ValidationStringency) -> SAMRecord {
        sized_record(name.len() as u8 + 1, name, tags, policy)
    }

    /// A record that can state another length of its name.
    fn sized_record(size: u8, name: &str, tags: &[u8], policy: ValidationStringency) -> SAMRecord {
        let mut bytes = Vec::new();
        let name_size = i32::from(size);
        for n in [-1, -1, name_size | 4680 << 16, 4 << 16, 4, -1, -1, 0] {
            bytes.extend_from_slice(&i32::to_le_bytes(n));
        }
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(b"\0\x12\x48\x1e\x1e\x1e\x1e");
        bytes.extend_from_slice(tags);
        let mut file = (bytes.len() as i32).to_le_bytes().to_vec();
        file.extend_from_slice(&bytes);
        let codec = BAMRecordCodec::new(None);
        let mut record = codec.decodeFrom(file.as_slice()).unwrap().unwrap();
        record.setValidationStringency(policy);
        record.intoReaderRecord().unwrap()
    }

    #[test]
    fn a_name_is_checked_without_keeping_it() {
        let kept = |record: &SAMRecord| {
            let raw = record.retained_bam.as_ref().unwrap();
            raw.recovered.as_ref().unwrap().name.get().is_some()
        };
        let good = record(b"", ValidationStringency::SILENT);
        good.checkReadName().unwrap();
        assert!(!kept(&good));
        assert_eq!(good.tryGetReadName().unwrap(), Some("read"));
        assert!(kept(&good));
        good.checkReadName().unwrap();
        // The messages of HTSJDK: the count is the stated length without the NUL.
        for (size, count) in [(0, -1), (255, 254)] {
            let bad = sized_record(size, "read", b"", ValidationStringency::SILENT);
            for _ in 0..2 {
                let error = bad.checkReadName().unwrap_err();
                let message = format!("offset 0, count {count}, length 11");
                assert_eq!(
                    error.className(),
                    "java.lang.StringIndexOutOfBoundsException"
                );
                assert_eq!(error.getMessageOrNull(), Some(message.as_str()));
            }
        }
    }

    #[test]
    fn a_check_of_the_name_fails_like_the_getter() {
        let names: [Option<&str>; 3] = [None, Some("other"), Some("é")];
        for name in ["read", "réad", "r\0d"] {
            for size in 0..=16 {
                let new = || sized_record(size, name, b"", ValidationStringency::SILENT);
                let check = |record: &SAMRecord| {
                    let checked = record.checkReadName().map_err(|e| e.to_string());
                    let read = record.tryGetReadName().map_err(|e| e.to_string());
                    assert_eq!(checked, read.map(drop), "{name} {size}");
                };
                check(&new());
                for other in names {
                    let mut record = new();
                    record.setReadName(other);
                    check(&record);
                    check(&record.clone());
                    record.setReadName(None);
                    check(&record);
                }
            }
        }
    }

    /// The logger asks for the name of every record, and counts none without a name to read.
    #[test]
    fn progress_fails_at_a_name_that_cannot_be_read() {
        use super::super::util::AbstractProgressLogger;
        let (sender, lines) = std::sync::mpsc::channel();
        let sink = move |parts: &[&str]| sender.send(parts[2].trim().to_owned()).unwrap();
        let mut progress = AbstractProgressLogger::new("records", "Read", 2, sink).unwrap();
        let good = sized_record(5, "read", b"", ValidationStringency::SILENT);
        let bad = sized_record(255, "read", b"", ValidationStringency::SILENT);
        assert!(!progress.record(&good).unwrap());
        let error = progress.record(&bad).unwrap_err();
        assert_eq!(
            error.className(),
            "java.lang.StringIndexOutOfBoundsException"
        );
        assert_eq!((progress.getCount(), lines.try_iter().count()), (1, 0));
        assert!(progress.record(&good).unwrap());
        assert_eq!(lines.try_iter().collect::<Vec<_>>(), ["2"]);
    }

    /// All that can be seen of the tags, with the bytes that a writer makes of them.
    fn seen(record: &SAMRecord) -> String {
        let mut bytes = Vec::new();
        let mut codec = BAMRecordCodec::new(None);
        let written = codec.encodeTo(&mut record.clone(), &mut bytes);
        let written = written.map_err(|e| e.to_string());
        let one = KEYS.map(|key| {
            let value = record.clone().getAttribute(key).map(|v| v.cloned());
            let text = record
                .clone()
                .getStringAttribute(key)
                .map(|v| v.map(str::to_owned));
            (value, text, record.clone().isUnsignedArrayAttribute(key))
        });
        format!(
            "{written:?} {bytes:?} {one:?} {:?}",
            record.clone().getAttributes()
        )
    }

    /// The same record with its tags in a list.
    fn listed(record: &SAMRecord) -> SAMRecord {
        let mut record = record.clone();
        record.tryGetBinaryAttributes().unwrap();
        record.attributes.materialize().unwrap();
        record
    }

    #[test]
    fn edits_of_packed_tags_equal_edits_of_the_list() {
        let mut random = Random(7);
        let mut packed = 0;
        for i in 0..4000 {
            let policy = [ValidationStringency::STRICT, ValidationStringency::SILENT][i % 2];
            let mut own = record(&random.tags(), policy);
            if i % 3 == 0 {
                own.getStringAttribute("PG").ok();
            }
            let mut list = listed(&own);
            for _ in 0..1 + random.below(20) {
                let (key, value) = (random.key(), random.value());
                let unsigned = random.below(30) == 0;
                let result = own.setAttributeWithSign(key, value.clone(), unsigned);
                let expected = list.setAttributeWithSign(key, value, unsigned);
                assert_eq!(result, expected);
                if let Some(tags) = &own.attributes.deferred {
                    let (index, bytes) = tags.indexed().unwrap();
                    let again = ScalarTags::skim(bytes).unwrap();
                    assert_eq!(index.fields(bytes), again.fields(bytes));
                    packed += 1;
                }
                if random.below(4) == 0 {
                    assert_eq!(seen(&own), seen(&list));
                }
                // What a getter leaves in the record must not outlive the next edit.
                let key = random.key();
                match random.below(6) {
                    0 | 1 => {
                        let value = own.getAttribute(key).map(|v| v.cloned());
                        assert_eq!(value, list.getAttribute(key).map(|v| v.cloned()));
                    }
                    2 => assert_eq!(own.getAttributes(), list.getAttributes()),
                    _ => {}
                }
            }
            assert_eq!(seen(&own), seen(&list));
            assert!(own.attributes == list.attributes);
        }
        assert!(packed > 4000, "{packed}");
    }

    #[test]
    fn copied_tags_equal_single_calls() {
        let mut random = Random(11);
        let (mut packed, mut refused) = (0, 0);
        for _ in 0..4000 {
            let mut own = record(&random.tags(), ValidationStringency::SILENT);
            let source = record(&random.tags(), ValidationStringency::STRICT);
            let mut list = listed(&own);
            let chosen: Vec<_> = KEYS.into_iter().filter(|_| random.below(2) == 0).collect();
            let asked = std::cell::RefCell::new(Vec::new());
            let select = |tag: &str| {
                asked.borrow_mut().push(tag.to_owned());
                chosen.contains(&tag)
            };
            own.set_tags_from(&source, select).unwrap();
            let mut asked = asked.into_inner();
            let entries = listed(&source).getAttributes().unwrap();
            let mut tags: Vec<_> = entries.iter().map(|entry| entry.tag.clone()).collect();
            asked.sort_unstable();
            tags.sort_unstable();
            assert_eq!(asked, tags);
            for entry in entries {
                if chosen.contains(&entry.tag.as_str()) {
                    list.setAttribute(entry.tag.as_str(), entry.value).unwrap();
                }
            }
            packed += usize::from(own.attributes.deferred.is_some());
            refused += usize::from(own.attributes.deferred.is_none() && !tags.is_empty());
            // Without a copied tag nobody has read those of this record, unlike its list.
            own.hasAttribute("PG").unwrap();
            assert_eq!(seen(&own), seen(&list));
        }
        assert!(packed > 2000 && refused > 200, "{packed}, {refused}");
    }

    #[test]
    fn a_copy_keeps_its_tags_when_the_original_is_edited() {
        let mut own = record(b"NMc\x01RGZid\0", ValidationStringency::STRICT);
        own.setAttribute("NM", Value::Integer(300)).unwrap();
        let copy = own.clone();
        let before = seen(&copy);
        own.setAttribute("NM", None).unwrap();
        assert!(own.attributes.deferred.is_some());
        assert_eq!(seen(&copy), before);
        assert_eq!(copy.getIntegerAttribute("NM"), Ok(Some(300)));
        assert_eq!(own.getIntegerAttribute("NM"), Ok(None));
    }

    /// The place of the damaged record among 600 in the order of the names, whether another one
    /// has the same name and flags, and the records in a run. HTSJDK reads HI if two records
    /// tie, and when its merge compares a record with itself.
    #[test]
    fn a_sort_by_name_fails_on_damaged_tags_that_the_comparator_reads() {
        struct Sink(usize);
        impl crate::htsjdk::samtools::SAMWriterSink for Sink {
            fn writeAlignment(
                &mut self,
                _: &mut SAMRecord,
            ) -> Result<(), crate::htsjdk::samtools::SAMWriterError> {
                self.0 += 1;
                Ok(())
            }
            fn writeHeader(
                &mut self,
                _: &str,
            ) -> Result<(), crate::htsjdk::samtools::SAMWriterError> {
                Ok(())
            }
            fn finish(&mut self) -> Result<(), crate::htsjdk::samtools::SAMWriterError> {
                Ok(())
            }
            fn getFilename(&self) -> Option<&str> {
                None
            }
        }
        let sort = |place: usize, tie: bool, limit: i32| {
            let mut writer = crate::htsjdk::samtools::SAMFileWriterImpl::withSink(Sink(0));
            writer
                .setSortOrder(crate::htsjdk::samtools::SortOrder::queryname, false)
                .unwrap();
            writer.setMaxRecordsInRam(limit).unwrap();
            writer.setHeader(SAMFileHeader::new()).unwrap();
            let mut result = Ok(());
            for i in 0..600 {
                let tags: &[u8] = if i == place {
                    b"HIc\x01XQq\x01"
                } else {
                    b"HIc\x01"
                };
                let name = if tie && i == place + 1 { place } else { i };
                let name = format!("read{name:03}");
                let row = named_record(&name, tags, ValidationStringency::SILENT);
                result = result.and_then(|()| writer.addAlignment(row));
            }
            let result = result.and_then(|()| writer.close());
            result
                .map(|()| writer.getWriter().0)
                .map_err(|e| (e.className(), e.getMessage()))
        };
        let damage = Err((
            "htsjdk.samtools.SAMFormatException",
            Some("Unrecognized tag type: q".to_owned()),
        ));
        // No run, runs that are sorted by keys, and shorter ones.
        for limit in [1000, 200, 100] {
            assert_eq!(sort(250, true, limit), damage, "{limit}");
        }
        assert_eq!(sort(250, false, 1000), Ok(600));
        for limit in [200, 100] {
            assert_eq!(sort(250, false, limit), Ok(600));
            assert_eq!(sort(0, false, limit), damage);
            assert_eq!(sort(590, false, limit), damage);
        }
    }

    #[test]
    fn a_damaged_tag_of_a_sort_run_fails_where_it_is_read() {
        let damaged = record(b"NMc\x01XABi\x09\0\0\0\x01", ValidationStringency::SILENT);
        let (mut run, mut again) = (Vec::new(), Vec::new());
        BAMRecordCodec::encode_mate_spill(&damaged, &mut run, &mut false).unwrap();
        let header = Arc::new(SAMFileHeader::new());
        let mut codec = BAMRecordCodec::new(None);
        for back in [
            BAMRecordCodec::decode_spill(&mut run.as_slice(), &header),
            SortingCollectionCodec::decode(&mut codec, &mut run.as_slice()),
        ] {
            let back = back.unwrap().unwrap();
            assert_eq!(back.getReadName(), Some("read"));
            again.clear();
            BAMRecordCodec::encode_mate_spill(&back, &mut again, &mut false).unwrap();
            assert_eq!(again, run);
            let error = back.getAttribute("NM").unwrap_err();
            assert_eq!(error.className(), "java.nio.BufferUnderflowException");
            assert_eq!(error.getMessageOrNull(), None);
        }
    }
}

#[cfg(test)]
mod program_editor_tests {
    use super::{BAMProgramEditor, SAMRecord};

    #[test]
    fn adjacent_reuse_and_failed_edits_preserve_exact_tag_bytes() {
        let wide = [b"ZZZ".as_slice(), &[b'x'; 291], b"\0RGZread\0"].concat();
        let inputs: &[&[u8]] = &[
            b"",
            b"RGZsample\0",
            b"RGZ\0",
            b"MCZ1M\0RGZread\0NMC\x02",
            b"MCZ1M\0RGZread\0NMC\x03",
            b"RGZsample\0DTZLB\0",
            b"PGZold\0",
            b"XAZbad",
            b"RGZbad\xff\0",
            b"CGZbad\0",
            b"RGZa\0RGZb\0",
            &wide,
        ];
        for pg in ["", "MarkDuplicates", "other"] {
            let mut editor = BAMProgramEditor::new(pg);
            for a in inputs {
                for b in inputs {
                    for (tag, len) in [(*a, 3), (*a, 3), (*b, 3), (*a, 3), (*a, 4)] {
                        let mut scratch = Vec::new();
                        let before =
                            SAMRecord::stage_final_program_tags(tag, len, pg, &mut scratch);
                        let after = editor.prepare(tag, len);
                        assert_eq!(before.is_some(), after.is_some());
                        if let Some(range) = before {
                            assert_eq!(editor.output, scratch);
                            assert_eq!(editor.group, range);
                        } else {
                            assert_eq!(editor.length, None);
                        }
                    }
                }
            }
        }
    }
}
