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
    DecodedTag, SAMBinaryTagAndUnsignedArrayValue, SAMBinaryTagAndValue as Node, SAMTag,
    SAMTagArray, SAMTagValue as Value, TextTagCodec,
};
use std::fmt;

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum SAMAttributeError {
    IllegalArgument(String),
    Runtime(String),
    Sam(String),
    NullPointer(String),
    Index(String),
}
impl SAMAttributeError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::Runtime(_) => "java.lang.RuntimeException",
            Self::Sam(_) => "htsjdk.samtools.SAMException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::Index(_) => "java.lang.ArrayIndexOutOfBoundsException",
        }
    }
    pub fn getMessage(&self) -> &str {
        match self {
            Self::IllegalArgument(s)
            | Self::Runtime(s)
            | Self::Sam(s)
            | Self::NullPointer(s)
            | Self::Index(s) => s,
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

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SAMRecordAttributes {
    attributes: Option<Node>,
}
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
        Self { attributes: None }
    }
    pub fn fromBinaryAttributes(attributes: Option<Node>) -> Self {
        Self { attributes }
    }
    pub fn setAttributes(&mut self, attributes: Option<Node>) {
        self.attributes = attributes;
    }
    pub fn getBinaryAttributes(&self) -> Option<&Node> {
        self.attributes.as_ref()
    }
    pub fn intoBinaryAttributes(self) -> Option<Node> {
        self.attributes
    }
    pub fn clearAttributes(&mut self) {
        self.attributes = None;
    }
    pub fn getAttributesBinarySize(&self) -> i32 {
        -1
    }
    pub fn getAttributes(&self) -> Result<Vec<SAMTagAndValue>, Error> {
        self.attributes
            .iter()
            .flat_map(Node::iter)
            .map(|node| {
                let key = SAMTag::makeStringTag(node.tag()).map_err(Error::Index)?;
                Ok(SAMTagAndValue::new(key, node.value().clone()))
            })
            .collect()
    }
    pub fn deepCopy(&self) -> Self {
        Self {
            attributes: self.attributes.as_ref().map(Node::deepCopy),
        }
    }
    fn find(&self, key: impl SAMAttributeKey) -> Result<Option<&Node>, Error> {
        let tag = key.binaryTag()?;
        Ok(self.attributes.as_ref().and_then(|n| n.find(tag)))
    }
    pub fn hasAttribute(&self, key: impl SAMAttributeKey) -> Result<bool, Error> {
        Ok(self.find(key)?.is_some())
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
        let Some(value) = value else {
            self.attributes = self.attributes.take().and_then(|head| head.remove(tag));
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
            None => self.attributes = Some(node),
            Some(head) => {
                head.insert(node)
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
        self.attributes
            .iter()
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
        match self.getAttribute(&key)? {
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
        let Some(head) = &self.attributes else {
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
    util::{QualityRecord, StringUtil},
    AlignmentBlock, Cigar, GenomicIndexUtil, SAMFileHeader, SAMFileSource, SAMFlag,
    SAMReadGroupRecord, SAMValidationError, SAMValidationErrorType, TextCigarCodec,
    ValidationStringency,
};
use std::{
    any::{Any, TypeId},
    collections::{HashMap, HashSet},
    hash::Hash,
    ops::{Deref, DerefMut},
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SAMRecordError {
    IllegalArgument(String),
    IllegalState(String),
    NullPointer(String),
    ClassCast(String),
    Index(String),
    Format(String),
    UnsupportedOperation(String),
    Attribute(SAMAttributeError),
}
impl SAMRecordError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::IllegalState(_) => "java.lang.IllegalStateException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::ClassCast(_) => "java.lang.ClassCastException",
            Self::Index(_) => "java.lang.ArrayIndexOutOfBoundsException",
            Self::Format(_) => "htsjdk.samtools.SAMFormatException",
            Self::UnsupportedOperation(_) => "java.lang.UnsupportedOperationException",
            Self::Attribute(e) => e.className(),
        }
    }

    pub fn getMessage(&self) -> &str {
        match self {
            Self::IllegalArgument(s)
            | Self::IllegalState(s)
            | Self::NullPointer(s)
            | Self::ClassCast(s)
            | Self::Index(s)
            | Self::Format(s)
            | Self::UnsupportedOperation(s) => s,
            Self::Attribute(e) => e.getMessage(),
        }
    }
}
impl From<SAMAttributeError> for SAMRecordError {
    fn from(e: SAMAttributeError) -> Self {
        Self::Attribute(e)
    }
}
impl std::error::Error for SAMRecordError {}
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
    name: String,
    index: OnceLock<i32>,
}
impl Default for Reference {
    fn default() -> Self {
        Self {
            name: SAMRecord::NO_ALIGNMENT_REFERENCE_NAME.to_owned(),
            index: OnceLock::new(),
        }
    }
}
impl Reference {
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
            Some(i) => SAMRecord::resolveNameFromIndex(i, h)?,
            None => name,
        };
        self.set_index(ix);
        self.name.clear();
        self.name.push_str(canonical);
        Ok(())
    }
}

/// A published version is immutable while another shallow copy can borrow it.
/// This lets a caller keep a byte slice across an edit to a different record
/// without holding a read lock or invalidating that slice.
#[derive(Default)]
pub(crate) struct RecordBytes {
    data: Vec<u8>,
    next: OnceLock<Arc<RecordBytes>>,
}

impl RecordBytes {
    pub(crate) fn new(data: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            data,
            next: OnceLock::new(),
        })
    }

    pub(crate) fn current(mut value: &Self) -> &[u8] {
        while let Some(next) = value.next.get() {
            value = next;
        }
        &value.data
    }

    pub(crate) fn edit(owner: &mut Arc<Self>) -> SAMRecordBufferMut<'_> {
        while let Some(next) = owner.next.get() {
            *owner = Arc::clone(next);
        }
        if Arc::strong_count(owner) == 1 {
            // This private type never exposes a weak reference. With one
            // strong reference, only the exclusive owner can create a new one.
            let data = &mut Arc::get_mut(owner).expect("unique record buffer").data;
            return SAMRecordBufferMut(BufferEdit::Exclusive(data));
        }
        let copy = Self::current(owner).to_vec();
        SAMRecordBufferMut(BufferEdit::Shared(owner, copy))
    }
}

impl Drop for RecordBytes {
    fn drop(&mut self) {
        // An old clone may have kept many published versions alive.
        let mut link = self.next.take();
        while let Some(next) = link {
            let Some(mut version) = Arc::into_inner(next) else {
                break;
            };
            link = version.next.take();
        }
    }
}

impl fmt::Debug for RecordBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(RecordBytes::current(self), f)
    }
}

enum BufferEdit<'a> {
    Exclusive(&'a mut [u8]),
    Shared(&'a mut Arc<RecordBytes>, Vec<u8>),
}

/// Mutable access to a record's bases or qualities. Drop this guard to make
/// the edited bytes visible to shallow clones. When the record is unshared,
/// the guard edits its allocation directly.
pub struct SAMRecordBufferMut<'a>(BufferEdit<'a>);

impl Deref for SAMRecordBufferMut<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match &self.0 {
            BufferEdit::Exclusive(data) => data,
            BufferEdit::Shared(_, data) => data,
        }
    }
}
impl DerefMut for SAMRecordBufferMut<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        match &mut self.0 {
            BufferEdit::Exclusive(data) => data,
            BufferEdit::Shared(_, data) => data,
        }
    }
}
impl Drop for SAMRecordBufferMut<'_> {
    fn drop(&mut self) {
        if let BufferEdit::Shared(owner, data) = &mut self.0 {
            if RecordBytes::current(owner) == data.as_slice() {
                return;
            }
            let next = RecordBytes::new(std::mem::take(data));
            while owner.next.set(Arc::clone(&next)).is_err() {
                **owner = Arc::clone(owner.next.get().expect("published version"));
            }
            **owner = next;
        }
    }
}

/// An in-memory SAM alignment. Each record shares the immutable header and
/// the input source. In-place edits affect existing shallow clones. Assigning
/// a new buffer detaches that field without changing the other clones.
/// Tag-array handles retain the sharing semantics of SAMRecordAttributes.
#[derive(Clone, Debug)]
pub struct SAMRecord {
    header: Option<Arc<SAMFileHeader>>,
    name: Option<String>,
    bases: Option<Arc<RecordBytes>>,
    qualities: Option<Arc<RecordBytes>>,
    reference: Reference,
    start: i32,
    mapq: i32,
    cigar_text: OnceLock<String>,
    cigar: OnceLock<Cigar>,
    blocks: OnceLock<Vec<AlignmentBlock>>,
    flags: i32,
    mate: Reference,
    mate_start: i32,
    insert_size: i32,
    attributes: SAMRecordAttributes,
    stringency: ValidationStringency,
    source: Option<Arc<SAMFileSource>>,
    transient: OnceLock<Arc<Mutex<TransientCache>>>,
}

impl Deref for SAMRecord {
    type Target = SAMRecordAttributes;
    fn deref(&self) -> &Self::Target {
        &self.attributes
    }
}
impl DerefMut for SAMRecord {
    fn deref_mut(&mut self) -> &mut Self::Target {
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
        Self {
            header: header.into(),
            name: None,
            bases: Some(Arc::default()),
            qualities: Some(Arc::default()),
            reference: Reference::default(),
            start: Self::NO_ALIGNMENT_START,
            mapq: Self::NO_MAPPING_QUALITY,
            cigar_text: OnceLock::from(Self::NO_ALIGNMENT_CIGAR.to_owned()),
            cigar: OnceLock::new(),
            blocks: OnceLock::new(),
            flags: 0,
            mate: Reference::default(),
            mate_start: 0,
            insert_size: 0,
            attributes: SAMRecordAttributes::new(),
            stringency: ValidationStringency::SILENT,
            source: None,
            transient: OnceLock::new(),
        }
    }

    pub fn getReadName(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub fn setReadName<'a>(&mut self, name: impl Into<Option<&'a str>>) {
        self.name = name.into().map(str::to_owned);
    }
    pub fn getReadNameLength(&self) -> RecordResult<i32> {
        self.getReadName()
            .map(|s| s.encode_utf16().count() as i32)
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
        self.qualities.clone()
    }

    pub(crate) fn setSharedBuffers(
        &mut self,
        bases: Arc<RecordBytes>,
        qualities: Arc<RecordBytes>,
    ) {
        self.bases = Some(bases);
        self.qualities = Some(qualities);
    }

    pub fn getReadBases(&self) -> Option<&[u8]> {
        self.bases.as_deref().map(RecordBytes::current)
    }
    pub fn getReadBasesMut(&mut self) -> Option<SAMRecordBufferMut<'_>> {
        self.bases.as_mut().map(RecordBytes::edit)
    }
    pub fn setReadBases(&mut self, value: impl Into<Option<Vec<u8>>>) {
        self.bases = value.into().map(RecordBytes::new);
    }
    pub fn getReadLength(&self) -> i32 {
        self.getReadBases().map_or(0, |s| s.len() as i32)
    }
    pub fn getReadString(&self) -> RecordResult<String> {
        match self.getReadBases() {
            None => Err(RecordError::NullPointer(
                "Cannot read the array length because \"readBases\" is null".into(),
            )),
            Some([]) => Ok(Self::NULL_SEQUENCE_STRING.into()),
            Some(seq) => Ok(StringUtil::bytesToString(seq)),
        }
    }
    pub fn setReadString<'a>(&mut self, value: impl Into<Option<&'a str>>) {
        self.setReadBases(value.into().map(|s| {
            if s == Self::NULL_SEQUENCE_STRING {
                return Vec::new();
            }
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
    pub fn getBaseQualities(&self) -> Option<&[u8]> {
        self.qualities.as_deref().map(RecordBytes::current)
    }
    pub fn getBaseQualitiesMut(&mut self) -> Option<SAMRecordBufferMut<'_>> {
        self.qualities.as_mut().map(RecordBytes::edit)
    }
    pub fn setBaseQualities(&mut self, value: impl Into<Option<Vec<u8>>>) {
        self.qualities = value.into().map(RecordBytes::new);
    }
    pub fn setBaseQualityString<'a>(
        &mut self,
        value: impl Into<Option<&'a str>>,
    ) -> RecordResult<()> {
        self.setBaseQualities(match value.into() {
            None => None,
            Some(Self::NULL_QUALS_STRING) => Some(Vec::new()),
            Some(s) => Some(decode_phred(s)?),
        });
        Ok(())
    }
    pub fn getBaseQualityString(&self) -> RecordResult<Option<String>> {
        match self.getBaseQualities() {
            None => Ok(None),
            Some([]) => Ok(Some(Self::NULL_QUALS_STRING.into())),
            Some(q) => encode_phred(q).map(Some),
        }
    }
    fn castString(&self, tag: SAMTag) -> RecordResult<Option<&str>> {
        match self.getAttribute(tag)? {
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
    pub fn getReadGroup(&self) -> RecordResult<Option<&SAMReadGroupRecord>> {
        let rg = self.castString(SAMTag::RG)?;
        Ok(rg.and_then(|id| self.getHeader()?.getReadGroup(id)))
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
    }
    pub fn getFileSource(&self) -> Option<&SAMFileSource> {
        self.source.as_deref()
    }
    pub fn setFileSource(&mut self, value: impl Into<Option<Arc<SAMFileSource>>>) {
        self.source = value.into();
    }
    pub fn getVariableBinaryRepresentation(&self) -> Option<&[u8]> {
        None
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
        if index == Self::NO_ALIGNMENT_REFERENCE_INDEX {
            return Ok(Self::NO_ALIGNMENT_REFERENCE_NAME);
        }
        header
            .ok_or_else(Self::missingHeader)?
            .getSequenceByIndex(index)
            .and_then(|s| s.getSequenceName())
            .ok_or_else(|| {
                RecordError::IllegalArgument(format!(
                    "Reference name for '{index}' not found in sequence dictionary."
                ))
            })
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
    pub fn getReferenceName(&self) -> &str {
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
    pub fn getReferenceIndex(&self) -> RecordResult<i32> {
        self.reference.index(self.getHeader())
    }
    pub fn getMateReferenceIndex(&self) -> RecordResult<i32> {
        self.mate.index(self.getHeader())
    }
    pub fn setReferenceIndex(&mut self, index: i32) -> RecordResult<()> {
        let name = Self::resolveNameFromIndex(index, self.header.as_deref())?;
        self.reference.name = name.into();
        self.reference.set_index(Some(index));
        Ok(())
    }
    pub fn setMateReferenceIndex(&mut self, index: i32) -> RecordResult<()> {
        let name = Self::resolveNameFromIndex(index, self.header.as_deref())?;
        self.mate.name = name.into();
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
        self.cigar_text = text
            .into()
            .map(|s| OnceLock::from(s.to_owned()))
            .unwrap_or_default();
        self.cigar.take();
        self.blocks.take();
    }
    pub fn getCigarString(&self) -> Option<&str> {
        if let Some(s) = self.cigar_text.get() {
            return Some(s);
        }
        let cigar = self.cigar.get()?;
        Some(
            self.cigar_text
                .get_or_init(|| TextCigarCodec::encode(cigar)),
        )
    }
    pub fn setCigar(&mut self, cigar: impl Into<Option<Cigar>>) {
        self.cigar = cigar.into().map(OnceLock::from).unwrap_or_default();
        self.cigar_text.take();
        self.blocks.take();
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
        let Some(text) = self.cigar_text.get() else {
            return Ok(None);
        };
        let decoded = TextCigarCodec::decode(text).map_err(|msg| {
            if msg.starts_with("Index ") {
                RecordError::Index(msg)
            } else {
                RecordError::IllegalArgument(msg)
            }
        })?;
        if self.cigar.set(decoded).is_ok() && self.shouldValidateCigar() {
            if let Some(errors) = self.validateCigar(-1)? {
                for error in errors {
                    if self.stringency == ValidationStringency::STRICT {
                        return Err(RecordError::Format(format!(
                            "SAM validation error: {error}"
                        )));
                    }
                    eprintln!("Ignoring SAM validation error: {error}");
                }
            }
        }
        Ok(self.cigar.get())
    }
    pub fn getCigar(&self) -> RecordResult<&Cigar> {
        self.getCigarOrNull()?
            .ok_or_else(|| RecordError::NullPointer("CIGAR is null".into()))
    }
    pub fn getCigarLength(&self) -> RecordResult<i32> {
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
        let cigar = match self.getCigar() {
            Ok(c) => c,
            Err(RecordError::IllegalArgument(msg)) => {
                return Ok(Some(vec![SAMValidationError::withRecordNumber(
                    SAMValidationErrorType::INVALID_CIGAR,
                    Some(&msg),
                    self.getReadName(),
                    recordNumber,
                )]))
            }
            Err(e) => return Err(e),
        };
        let index = self.getReferenceIndex()?;
        let blocks = self.getAlignmentBlocks()?;
        let mut errors = cigar.isValid(self.getReadName(), recordNumber);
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
                        self.getReadName(),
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
        let start = self.start.wrapping_sub(1);
        let mut end = self.getAlignmentEnd()?;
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
        let mate = if self.reference.name == self.mate.name && self.reference.name != "*" {
            "="
        } else {
            self.getMateReferenceName()
        };
        let mut result = format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.getReadName().unwrap_or("null"),
            self.flags,
            self.reference.name,
            self.start,
            self.mapq,
            self.getCigarString().unwrap_or("null"),
            mate,
            self.mate_start,
            self.insert_size,
            self.getReadString()?,
            self.getBaseQualityString()?.as_deref().unwrap_or("null")
        );
        for tag in self.textTags()? {
            result.push('\t');
            result.push_str(&tag);
        }
        Ok(result)
    }
    pub fn toString(&self) -> RecordResult<String> {
        self.getSAMString()
    }

    pub fn deepCopy(&self) -> RecordResult<Self> {
        let mut copy = Self::new(self.header.clone());
        copy.name = self.name.clone();
        copy.setReadBases(
            self.getReadBases()
                .ok_or_else(|| {
                    RecordError::NullPointer(
                        "Cannot read the array length because \"original\" is null".into(),
                    )
                })?
                .to_vec(),
        );
        copy.setBaseQualities(
            self.getBaseQualities()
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
        copy.setCigarString(self.getCigarString());
        copy.flags = self.flags;
        copy.mate_start = self.mate_start;
        copy.insert_size = self.insert_size;
        copy.stringency = self.stringency;
        copy.attributes = self.attributes.deepCopy();
        Ok(copy)
    }

    pub fn eagerDecode(&self) -> RecordResult<()> {
        self.getCigarOrNull()?;
        self.getCigarString();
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
        Ok(self.name == other.name
            && self.attributes == other.attributes
            && self.getBaseQualities() == other.getBaseQualities()
            && self.cigar == other.cigar
            && self.mate.name == other.mate.name
            && self.getReadBases() == other.getReadBases()
            && self.reference.name == other.reference.name)
    }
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
            self.getBinaryAttributes().map_or(0, Node::hashCode),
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
type TransientCache = HashMap<TypeId, Box<dyn Any + Send + Sync>>;
type TransientMap<K> = HashMap<K, Option<TransientValue>>;

impl SAMRecord {
    /// Return a shared handle to the cached object. Use Arc::downcast to
    /// recover its type. Use the same Rust key type for every operation.
    pub fn getTransientAttribute<K: Eq + Hash + Send + Sync + 'static>(
        &self,
        key: K,
    ) -> Option<TransientValue> {
        let cache = self
            .transient
            .get()?
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let map = cache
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
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let map = cache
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
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let map = cache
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
            || self.name != SAMRecord::NO_ALIGNMENT_REFERENCE_NAME
    }
}

impl SAMRecord {
    fn validatePosition(
        &self,
        reference: &Reference,
        start: i32,
        mate: bool,
        firstOnly: bool,
        errors: &mut Vec<SAMValidationError>,
    ) {
        use SAMValidationErrorType::{INVALID_ALIGNMENT_START, INVALID_REFERENCE_INDEX};
        let mut report = |kind, message: &str| {
            let name = self.getReadName();
            if mate {
                errors.push(SAMValidationError::new(
                    kind,
                    Some(&format!("Mate {message}")),
                    name,
                ));
            } else {
                errors.push(SAMValidationError::new(kind, Some(message), name));
            }
        };
        if !reference.has_name() {
            if start != 0 {
                report(
                    INVALID_ALIGNMENT_START,
                    "Alignment start should be 0 because reference name = *.",
                );
            }
            return;
        }
        if start == 0 {
            report(
                INVALID_ALIGNMENT_START,
                "Alignment start should != 0 because reference name != *.",
            );
            if firstOnly {
                return;
            }
        }
        let Some(header) = self
            .getHeader()
            .filter(|h| !h.getSequenceDictionary().isEmpty())
        else {
            return;
        };
        // Do not force a lazy index lookup: the upstream check distinguishes
        // a missing cached index from an already resolved index of -1.
        let seq = match reference.index.get() {
            Some(&index) => header.getSequenceByIndex(index),
            None => header.getSequence(reference.name.as_str()),
        };
        match seq {
            None=>report(INVALID_REFERENCE_INDEX,"Reference sequence not found in sequence dictionary."),
            Some(s) if start>s.getSequenceLength()=>report(INVALID_ALIGNMENT_START,&format!(
                "Alignment start ({start}) must be <= reference sequence length ({}) on reference {}",
                s.getSequenceLength(),s.getSequenceName().unwrap_or("null"))),
            Some(_)=>(),
        }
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
        use SAMValidationErrorType::*;
        let mut errors = Vec::new();
        macro_rules! report {
            ($kind:ident,$message:expr) => {{
                errors.push(SAMValidationError::new(
                    $kind,
                    Some($message),
                    self.getReadName(),
                ));
                if firstOnly {
                    return Ok(Some(errors));
                }
            }};
        }
        if !self.getReadPairedFlag() {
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
                if flag.isSet(self.flags) {
                    report!(kind, msg);
                }
            }
            if self.header.is_some()
                && self.getMateReferenceIndex()? != Self::NO_ALIGNMENT_REFERENCE_INDEX
            {
                report!(
                    INVALID_MATE_REF_INDEX,
                    "MRNM should not be set for unpaired read."
                );
            }
            if self.getMateReferenceName() != Self::NO_ALIGNMENT_REFERENCE_NAME {
                report!(
                    INVALID_UNPAIRED_MATE_REFERENCE,
                    &format!(
                        "Unpaired read mate reference is {} not * for unpaired read",
                        self.getMateReferenceName()
                    )
                );
            }
        } else {
            self.validatePosition(&self.mate, self.mate_start, true, firstOnly, &mut errors);
            if firstOnly && !errors.is_empty() {
                return Ok(Some(errors));
            }
            if !self.mate.has_name() && !self.getMateUnmappedFlag()? {
                report!(
                    INVALID_FLAG_MATE_UNMAPPED,
                    "Mapped mate should have mate reference name"
                );
            }
            if !self.getFirstOfPairFlag()? && !self.getSecondOfPairFlag()? {
                report!(
                    PAIRED_READ_NOT_MARKED_AS_FIRST_OR_SECOND,
                    "Paired read should be marked as first of pair or second of pair."
                );
            }
        }
        if self.insert_size < -Self::MAX_INSERT_SIZE {
            report!(INVALID_INSERT_SIZE, "Insert size out of range");
        }
        if self.getReadUnmappedFlag() {
            if self.isSecondaryAlignment() {
                report!(
                    INVALID_FLAG_NOT_PRIM_ALIGNMENT,
                    "Secondary alignment flag should not be set for unmapped read."
                );
            }
            if self.getSupplementaryAlignmentFlag() {
                report!(
                    INVALID_FLAG_SUPPLEMENTARY_ALIGNMENT,
                    "Supplementary alignment flag should not be set for unmapped read."
                );
            }
            if self.mapq != 0 {
                report!(
                    INVALID_MAPPING_QUALITY,
                    "MAPQ should be 0 for unmapped read."
                );
            }
        } else {
            if self.mapq >= 256 {
                report!(INVALID_MAPPING_QUALITY, "MAPQ should be < 256.");
            }
            if self.getCigarLength()? == 0 {
                report!(
                    INVALID_CIGAR,
                    "CIGAR should have > zero elements for mapped read."
                );
            }
            if self
                .getHeader()
                .is_some_and(|h| h.getSequenceDictionary().isEmpty())
            {
                report!(MISSING_SEQUENCE_DICTIONARY, "Empty sequence dictionary.");
            }
            if !self.reference.has_name() {
                report!(
                    INVALID_FLAG_READ_UNMAPPED,
                    "Mapped read should have valid reference name"
                );
            }
        }
        if let Some(rg) = self.castString(SAMTag::RG)? {
            if self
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
        self.validatePosition(&self.reference, self.start, false, false, &mut errors);
        if firstOnly && !errors.is_empty() {
            return Ok(Some(errors));
        }
        let read_len = self.getReadLength();
        let qual_len=self.getBaseQualities().ok_or_else(||RecordError::NullPointer(
            "Cannot read the array length because the return value of \"htsjdk.samtools.SAMRecord.getBaseQualities()\" is null".into()))?.len() as i32;
        if read_len != qual_len && qual_len != 0 {
            report!(
                MISMATCH_READ_LENGTH_AND_QUALS_LENGTH,
                "Read length does not match quals length"
            );
        }
        if self.getMateReferenceName() == Self::NO_ALIGNMENT_REFERENCE_NAME
            && self.mate_start != Self::NO_ALIGNMENT_START
        {
            // The original diagnostic reports the primary start.
            report!(
                INVALID_UNALIGNED_MATE_START,
                &format!(
                    "The unaligned mate start position is {}, should be 0",
                    self.start
                )
            );
        }
        if read_len != 0 {
            let cigar_len = self.getCigar()?.getReadLength();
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
            let mut bases = self.getReadBasesMut().ok_or_else(|| {
                RecordError::NullPointer(
                    "Cannot read the array length because \"bases\" is null".into(),
                )
            })?;
            reverse_complement(&mut bases);
            drop(bases);
            let mut quals = self.getBaseQualitiesMut().ok_or_else(|| {
                RecordError::NullPointer(
                    "Cannot read the array length because \"array\" is null".into(),
                )
            })?;
            quals.reverse();
        } else {
            let mut bases=self.getReadBases().ok_or_else(||RecordError::NullPointer(
                "Cannot invoke \"[B.clone()\" because the return value of \"htsjdk.samtools.SAMRecord.getReadBases()\" is null".into()))?.to_vec();
            reverse_complement(&mut bases);
            self.setReadBases(bases);
            let mut quals=self.getBaseQualities().ok_or_else(||RecordError::NullPointer(
                "Cannot invoke \"[B.clone()\" because the return value of \"htsjdk.samtools.SAMRecord.getBaseQualities()\" is null".into()))?.to_vec();
            quals.reverse();
            self.setBaseQualities(quals);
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
