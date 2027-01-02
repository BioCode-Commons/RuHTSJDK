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

//! Typed scalar and array attributes and the ordered SAM binary tag list.
//! Characters are single UTF-16 code units. Byte arrays hold raw octets,
//! interpreted as signed Java bytes for equality and hashing.
#![allow(non_snake_case)]

use super::{
    util::{BinaryCodec, TupleElement},
    SAMTag,
};
use std::{
    fmt,
    sync::{Arc, RwLock},
};

/// Fixed-length array. A shallow copy shares subsequent element updates.
/// No lock guard escapes the array API.
#[derive(Clone, Debug)]
pub struct SAMTagArray<T> {
    storage: Arc<RwLock<Box<[T]>>>,
    // Java returns an unsigned wrapper from TextTagCodec.decode(). Keep
    // that provenance on this view, independent of the shared array.
    text_unsigned: bool,
}
impl<T> From<Vec<T>> for SAMTagArray<T> {
    fn from(data: Vec<T>) -> Self {
        Self {
            storage: Arc::new(RwLock::new(data.into_boxed_slice())),
            text_unsigned: false,
        }
    }
}
impl<T: Copy> SAMTagArray<T> {
    pub fn len(&self) -> usize {
        self.read(<[T]>::len)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, i: usize) -> Option<T> {
        self.read(|s| s.get(i).copied())
    }
    pub fn set(&self, i: usize, value: T) -> Result<(), String> {
        let mut array = self.storage.write().unwrap_or_else(|e| e.into_inner());
        let len = array.len();
        *array
            .get_mut(i)
            .ok_or_else(|| format!("Index {i} out of bounds for length {len}"))? = value;
        Ok(())
    }
    pub fn toVec(&self) -> Vec<T> {
        self.read(<[T]>::to_vec)
    }
    pub(crate) fn sharesStorage(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.storage, &other.storage)
    }
    pub(super) fn read<R>(&self, f: impl FnOnce(&[T]) -> R) -> R {
        f(&self.storage.read().unwrap_or_else(|e| e.into_inner()))
    }
    fn deep_copy(&self) -> Self {
        let mut copy = Self::from(self.toVec());
        copy.text_unsigned = self.text_unsigned;
        copy
    }
    fn same(&self, other: &Self, eq: impl Fn(&[T], &[T]) -> bool) -> bool {
        self.sharesStorage(other) || self.read(|left| other.read(|right| eq(left, right)))
    }
    fn hash(&self, f: impl Fn(T) -> i32) -> i32 {
        self.read(|values| {
            values
                .iter()
                .fold(1i32, |h, &x| h.wrapping_mul(31).wrapping_add(f(x)))
        })
    }
}

#[derive(Debug, Clone)]
pub enum SAMTagValue {
    Byte(i8),
    Short(i16),
    Integer(i32),
    Long(i64),
    Character(u16),
    Float(f32),
    String(String),
    ByteArray(SAMTagArray<u8>),
    ShortArray(SAMTagArray<i16>),
    IntArray(SAMTagArray<i32>),
    FloatArray(SAMTagArray<f32>),
}
macro_rules! values {
    ($($ty:ty=>$kind:ident),+ $(,)?)=>{
        $(impl From<$ty> for SAMTagValue {
            fn from(value:$ty)->Self {Self::$kind(value.into())}
        })+
    }
}
values!(Vec<u8> => ByteArray,Vec<i16> => ShortArray,Vec<i32> => IntArray,Vec<f32> => FloatArray,&str=>String);
macro_rules! scalars {
    ($($ty:ty=>$kind:ident),+ $(,)?)=>{
        $(impl From<$ty> for SAMTagValue {
            fn from(value:$ty)->Self {Self::$kind(value)}
        })+
    }
}
scalars!(i8=>Byte,i16=>Short,i32=>Integer,i64=>Long,u16=>Character,f32=>Float,String=>String);

fn float_bits(x: f32) -> i32 {
    if x.is_nan() {
        0x7fc00000
    } else {
        x.to_bits() as i32
    }
}
impl PartialEq for SAMTagValue {
    fn eq(&self, other: &Self) -> bool {
        use SAMTagValue::*;
        match (self, other) {
            (Byte(x), Byte(y)) => x == y,
            (Short(x), Short(y)) => x == y,
            (Integer(x), Integer(y)) => x == y,
            (Long(x), Long(y)) => x == y,
            (Character(x), Character(y)) => x == y,
            (String(x), String(y)) => x == y,
            (Float(x), Float(y)) => float_bits(*x) == float_bits(*y),
            (ByteArray(x), ByteArray(y)) => x.same(y, |a, b| a == b),
            (ShortArray(x), ShortArray(y)) => x.same(y, |a, b| a == b),
            (IntArray(x), IntArray(y)) => x.same(y, |a, b| a == b),
            (FloatArray(x), FloatArray(y)) => x.same(y, |a, b| {
                a.iter()
                    .copied()
                    .map(float_bits)
                    .eq(b.iter().copied().map(float_bits))
            }),
            _ => false,
        }
    }
}
impl Eq for SAMTagValue {}
impl SAMTagValue {
    pub(super) fn set_text_unsigned(&mut self, flag: bool) {
        match self {
            Self::ByteArray(a) => a.text_unsigned = flag,
            Self::ShortArray(a) => a.text_unsigned = flag,
            Self::IntArray(a) => a.text_unsigned = flag,
            _ => unreachable!("only integer arrays have unsigned wrappers"),
        }
    }
    pub(super) fn is_text_unsigned(&self) -> bool {
        match self {
            Self::ByteArray(a) => a.text_unsigned,
            Self::ShortArray(a) => a.text_unsigned,
            Self::IntArray(a) => a.text_unsigned,
            _ => false,
        }
    }
    pub fn className(&self) -> &'static str {
        match self {
            Self::Byte(_) => "java.lang.Byte",
            Self::Short(_) => "java.lang.Short",
            Self::Integer(_) => "java.lang.Integer",
            Self::Long(_) => "java.lang.Long",
            Self::Character(_) => "java.lang.Character",
            Self::String(_) => "java.lang.String",
            Self::Float(_) => "java.lang.Float",
            Self::ByteArray(_) => "[B",
            Self::ShortArray(_) => "[S",
            Self::IntArray(_) => "[I",
            Self::FloatArray(_) => "[F",
        }
    }
    pub fn asInteger(&self) -> Option<i64> {
        match self {
            Self::Byte(v) => Some(i64::from(*v)),
            Self::Short(v) => Some(i64::from(*v)),
            Self::Integer(v) => Some(i64::from(*v)),
            Self::Long(v) => Some(*v),
            _ => None,
        }
    }
    pub fn hashCode(&self) -> i32 {
        match self {
            Self::Byte(v) => i32::from(*v),
            Self::Short(v) => i32::from(*v),
            Self::Integer(v) => *v,
            Self::Long(v) => v.javaHashCode(),
            Self::Character(v) => i32::from(*v),
            Self::String(v) => v.javaHashCode(),
            Self::Float(v) => float_bits(*v),
            Self::ByteArray(v) => v.hash(|x| i32::from(x as i8)),
            Self::ShortArray(v) => v.hash(i32::from),
            Self::IntArray(v) => v.hash(|x| x),
            Self::FloatArray(v) => v.hash(float_bits),
        }
    }
    pub fn deepCopy(&self) -> Self {
        match self {
            Self::ByteArray(a) => Self::ByteArray(a.deep_copy()),
            Self::ShortArray(a) => Self::ShortArray(a.deep_copy()),
            Self::IntArray(a) => Self::IntArray(a.deep_copy()),
            Self::FloatArray(a) => Self::FloatArray(a.deep_copy()),
            _ => self.clone(),
        }
    }
}

/// Values and keys are immutable after construction. Array elements remain
/// writable. insert updates the head in place, and remove returns a new
/// optional head. Copying, comparison and destruction use bounded stack space.
pub struct SAMBinaryTagAndValue {
    tag: i16,
    value: SAMTagValue,
    unsigned: bool,
    next: Option<Box<Self>>,
}
impl SAMBinaryTagAndValue {
    #[allow(non_upper_case_globals)]
    pub const serialVersionUID: i64 = 1;
    pub fn new(tag: i16, value: impl Into<SAMTagValue>) -> Result<Self, String> {
        Self::fromOptionalValue(tag, Some(value.into()))
    }
    pub(crate) fn fromOptionalValue(tag: i16, value: Option<SAMTagValue>) -> Result<Self, String> {
        let value = value.ok_or("SAMBinaryTagAndValue value may not be null")?;
        if !Self::isAllowedAttributeValue(&value) {
            return Err(format!(
                "Attribute type class {} not supported. Tag: {}",
                value.className(),
                SAMTag::makeStringTag(tag)?
            ));
        }
        Ok(Self::decoded(tag, value, false))
    }
    pub fn isAllowedAttributeValue(value: &SAMTagValue) -> bool {
        match value {
            SAMTagValue::Long(x) => (i64::from(i32::MIN)..=BinaryCodec::MAX_UINT).contains(x),
            _ => true,
        }
    }
    pub(super) fn decoded(tag: i16, value: SAMTagValue, unsigned: bool) -> Self {
        Self {
            tag,
            value,
            unsigned,
            next: None,
        }
    }
    pub(super) fn append(&mut self, node: Self) -> &mut Self {
        debug_assert!(self.next.is_none() && node.next.is_none());
        self.next.insert(Box::new(node))
    }
    pub(super) fn takeNext(&mut self) -> Option<Self> {
        self.next.take().map(|node| *node)
    }
    pub(super) fn prepend(mut self, tail: Option<Self>) -> Self {
        self.next = tail.map(Box::new);
        self
    }
    pub fn tag(&self) -> i16 {
        self.tag
    }
    pub fn value(&self) -> &SAMTagValue {
        &self.value
    }
    pub fn getNext(&self) -> Option<&Self> {
        self.next.as_deref()
    }
    pub fn isUnsignedArray(&self) -> bool {
        self.unsigned
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    /// HTSJDK hashes the current node only, although equality checks the tail.
    pub fn hashCode(&self) -> i32 {
        (31 * i32::from(self.tag)).wrapping_add(self.value.hashCode())
    }
    pub fn cloneValue(&self) -> SAMTagValue {
        self.value.deepCopy()
    }
    pub fn iter(&self) -> impl Iterator<Item = &Self> {
        std::iter::successors(Some(self), |node| node.getNext())
    }
    fn duplicate(&self, deep: bool) -> Self {
        let duplicate_node = |node: &Self| {
            Self::decoded(
                node.tag,
                if deep {
                    node.cloneValue()
                } else {
                    node.value.clone()
                },
                node.unsigned,
            )
        };
        let mut out = duplicate_node(self);
        let mut tail = &mut out;
        for node in self.iter().skip(1) {
            tail = tail.next.insert(Box::new(duplicate_node(node)));
        }
        out
    }
    pub fn copy(&self) -> Self {
        self.duplicate(false)
    }
    pub fn deepCopy(&self) -> Self {
        self.duplicate(true)
    }

    pub fn insert(&mut self, attr: impl Into<Option<Self>>) -> Result<&mut Self, &'static str> {
        let Some(mut attr) = attr.into() else {
            return Ok(self);
        };
        if attr.next.is_some() {
            return Err("Can only insert single tag/value combinations.");
        }
        let mut cursor = &mut *self;
        loop {
            if attr.tag < cursor.tag {
                std::mem::swap(&mut attr, cursor);
                cursor.next = Some(Box::new(attr));
                break;
            }
            if attr.tag == cursor.tag {
                attr.next = cursor.next.take();
                *cursor = attr;
                break;
            }
            match &mut cursor.next {
                Some(next) => cursor = next,
                slot @ None => {
                    *slot = Some(Box::new(attr));
                    break;
                }
            }
        }
        Ok(self)
    }
    pub fn remove(mut self, tag: i16) -> Option<Self> {
        if self.tag == tag {
            return self.next.take().map(|rest| *rest);
        }
        let mut current = &mut self;
        while let Some(next) = current.next.as_ref() {
            if next.tag == tag {
                current.next = current.next.take().and_then(|mut node| node.next.take());
                break;
            }
            current = current.next.as_deref_mut().expect("nonempty successor");
        }
        Some(self)
    }
    pub fn find(&self, tag: i16) -> Option<&Self> {
        self.iter()
            .take_while(|n| n.tag <= tag)
            .find(|n| n.tag == tag)
    }
}
impl Clone for SAMBinaryTagAndValue {
    fn clone(&self) -> Self {
        self.copy()
    }
}
impl Drop for SAMBinaryTagAndValue {
    fn drop(&mut self) {
        let mut next = self.next.take();
        while let Some(mut node) = next {
            next = node.next.take();
        }
    }
}
impl PartialEq for SAMBinaryTagAndValue {
    fn eq(&self, other: &Self) -> bool {
        let nodes = |n: &Self| (n.tag, n.unsigned);
        let mut rhs = other.iter();
        for a in self.iter() {
            let Some(b) = rhs.next() else {
                return false;
            };
            if nodes(a) != nodes(b) || a.value != b.value {
                return false;
            }
        }
        rhs.next().is_none()
    }
}
impl Eq for SAMBinaryTagAndValue {}
impl fmt::Debug for SAMBinaryTagAndValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.iter().map(|n| (n.tag, n.unsigned, &n.value)))
            .finish()
    }
}
