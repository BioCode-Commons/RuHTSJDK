//! SAMRecord and its attributes as a script sees them.

use super::{
    alignment::{header_object, problems, Header},
    ambiguous,
    cigar::{Block, ScriptCigar},
    collections::{enums, fixed_list, list, Constant, JavaEnum, JavaSet, Names},
    host::{
        class_of, instance, is_array, java_equals, lend, lend_value, stop_unavailable, Argument,
        Bytes, Character, ClassBuilder, Exception, Instance, IntoScript, JavaClass, New, Omittable,
        Text,
    },
};
use crate::htsjdk::samtools::{
    SAMAttributeError, SAMFlag, SAMRecord, SAMRecordError, SAMTagArray, SAMTagValue,
    ValidationStringency,
};
use boa_engine::{Context, JsData, JsObject, JsResult, JsString, JsValue};
use boa_gc::{Finalize, GcRefCell, Trace};
use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    sync::Arc,
};

impl From<SAMRecordError> for Exception {
    fn from(error: SAMRecordError) -> Self {
        Self::from_error(error.className(), error.getMessageOrNull(), error.clone())
    }
}
impl From<SAMAttributeError> for Exception {
    fn from(error: SAMAttributeError) -> Self {
        Self::from_error(error.className(), error.getMessageOrNull(), error.clone())
    }
}
enums!(ValidationStringency => "htsjdk.samtools.ValidationStringency");

impl JavaEnum for SAMFlag {
    const CLASS: &'static str = "htsjdk.samtools.SAMFlag";
    fn constant(self) -> &'static str {
        self.name()
    }
    fn position(self) -> i32 {
        self.ordinal()
    }
    fn describe(class: &mut ClassBuilder<'_, Constant<Self>>) {
        class
            .method("intValue", |f, ()| f.0.intValue())
            .method("getLabel", |f, ()| f.0.getLabel())
            .method("getDescription", |f, ()| f.0.getDescription())
            .method("isSet", |f, (flags,): (i32,)| f.0.isSet(flags))
            .method("isUnset", |f, (flags,): (i32,)| f.0.isUnset(flags));
    }
}

// ---------------------------------------------------------------- attributes

fn tag_value(value: &SAMTagValue, context: &mut Context) -> JsResult<JsValue> {
    let value = match value {
        SAMTagValue::Byte(v) => Ok(i32::from(*v).into()),
        SAMTagValue::Short(v) => Ok(i32::from(*v).into()),
        SAMTagValue::Integer(v) => Ok((*v).into()),
        SAMTagValue::Long(v) => v.into_script(context),
        SAMTagValue::Float(v) => v.into_script(context),
        SAMTagValue::Character(c) => Character(*c).into_script(context),
        SAMTagValue::String(s) => s.as_str().into_script(context),
        SAMTagValue::ByteArray(a) => a.read(|bytes| Bytes(bytes).into_script(context)),
        SAMTagValue::ShortArray(a) => a.toVec().into_script(context),
        SAMTagValue::IntArray(a) => a.toVec().into_script(context),
        SAMTagValue::FloatArray(a) => a.toVec().into_script(context),
    }?;
    lend_value(value, "getAttribute", context)
}

/// The elements of a script array or a Java byte[] as bytes.
fn bytes_of(value: &JsValue, context: &mut Context) -> JsResult<Option<Vec<u8>>> {
    if value.is_null_or_undefined() {
        return Ok(None);
    }
    if !value.as_object().is_some_and(|object| is_array(&object)) {
        return Err(Exception::cast(value, "[B").throw(context));
    }
    let items = super::collections::elements(value, context)?
        .ok_or_else(|| Exception::cast(value, "[B").throw(context))?;
    items
        .iter()
        .map(|item| item.to_int8(context).map(|byte| byte as u8))
        .collect::<JsResult<_>>()
        .map(Some)
}

/// A Java byte[]. The record keeps the array itself, so the script can still
/// change the record with it.
fn java_bytes(value: &JsValue) -> Option<JsObject> {
    value
        .as_object()
        .filter(|object| class_of(object).is_some_and(|class| class.name == "[B"))
}

/// A Java array as the value of an attribute.
fn array_value(object: &JsObject, context: &mut Context) -> JsResult<Option<SAMTagValue>> {
    let kind = class_of(object).map_or("", |class| class.name);
    if !matches!(kind, "[B" | "[S" | "[I" | "[F") {
        return Ok(None);
    }
    let items = super::collections::indexed_elements(object, context)?;
    let mut numbers = items.iter();
    Ok(Some(match kind {
        "[B" => numbers
            .map(|item| item.to_int8(context).map(|item| item as u8))
            .collect::<JsResult<Vec<_>>>()?
            .into(),
        "[S" => numbers
            .map(|item| item.to_int16(context))
            .collect::<JsResult<Vec<_>>>()?
            .into(),
        "[I" => numbers
            .map(|item| item.to_i32(context))
            .collect::<JsResult<Vec<_>>>()?
            .into(),
        _ => numbers
            .try_fold(Vec::new(), |mut all, item| {
                all.push(item.to_number(context)? as f32);
                Ok::<_, boa_engine::JsError>(all)
            })?
            .into(),
    }))
}

/// The value of setAttribute. None removes the tag.
fn attribute_value(
    tag: &str,
    value: &JsValue,
    context: &mut Context,
) -> JsResult<Option<SAMTagValue>> {
    let rejected = |class: &str, context: &mut Context| {
        Err(Exception::argument(format!(
            "Attribute type class {class} not supported. Tag: {tag}"
        ))
        .throw(context))
    };
    if value.is_null() {
        return Ok(None);
    }
    if let Some(text) = value.as_string() {
        return Ok(Some(SAMTagValue::String(text.to_std_string_lossy())));
    }
    if let Some(number) = value.as_number() {
        let integer = number as i32;
        return if f64::from(integer) == number {
            Ok(Some(SAMTagValue::Integer(integer)))
        } else {
            rejected("java.lang.Double", context)
        };
    }
    if let Some(object) = value.as_object() {
        if let Some(character) = object.downcast_ref::<Character>() {
            return Ok(Some(SAMTagValue::Character(character.0)));
        }
        if let Some(array) = array_value(&object, context)? {
            return Ok(Some(array));
        }
        let class = class_of(&object).map_or(
            "org.openjdk.nashorn.api.scripting.ScriptObjectMirror",
            |class| class.name,
        );
        return rejected(class, context);
    }
    rejected(
        if value.is_boolean() {
            "java.lang.Boolean"
        } else {
            "org.openjdk.nashorn.internal.runtime.Undefined"
        },
        context,
    )
}

/// A two-letter tag or its binary form.
enum TagKey {
    Name(String),
    Binary(i16),
}
impl Argument for TagKey {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        if value.is_number() {
            return Ok(Self::Binary(i32::read(value, context)? as i16));
        }
        match value.as_string() {
            Some(name) => Ok(Self::Name(name.to_std_string_lossy())),
            None if value.is_boolean() => {
                Ok(Self::Name(value.to_string(context)?.to_std_string_lossy()))
            }
            None => Err(ambiguous(context)),
        }
    }
}

/// A tag argument of a method without the binary form.
struct TagName(String);
impl Argument for TagName {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        match Text::read(value, context)?.0 {
            Some(name) => Ok(Self(name)),
            None => Err(ambiguous(context)),
        }
    }
}

/// SAMRecord.SAMTagAndValue, whose fields are public.
#[derive(Trace, Finalize, JsData)]
struct TagAndValue {
    #[unsafe_ignore_trace]
    tag: String,
    value: JsValue,
}
impl JavaClass for TagAndValue {
    const CLASS: &'static str = "htsjdk.samtools.SAMRecord$SAMTagAndValue";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .property("tag", |t, context| t.tag.as_str().into_script(context))
            .property("value", |t, _| Ok(t.value.clone()));
    }
}

// -------------------------------------------------------------------- record

/// The record under test. The getters run on the record of the caller, which
/// keeps what they decode, and the setters change what the caller writes.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct Record {
    #[unsafe_ignore_trace]
    record: RefCell<SAMRecord>,
    /// The caller has the record back. A change of the script would be lost.
    #[unsafe_ignore_trace]
    released: Cell<bool>,
    /// The script can assign to an element of an array.
    element_changes: bool,
    /// Java hands out the arrays of the record itself. If the script can
    /// assign to an element, these are compared with the record.
    bases: GcRefCell<Option<JsObject>>,
    qualities: GcRefCell<Option<JsObject>>,
    cigar: GcRefCell<Option<JsObject>>,
    blocks: GcRefCell<Option<JsObject>>,
    transient: GcRefCell<Vec<(JsValue, JsValue)>>,
}

impl Record {
    pub(crate) fn new(record: SAMRecord, element_changes: bool) -> Self {
        Self {
            record: RefCell::new(record),
            released: Cell::new(false),
            element_changes,
            bases: GcRefCell::default(),
            qualities: GcRefCell::default(),
            cigar: GcRefCell::default(),
            blocks: GcRefCell::default(),
            transient: GcRefCell::default(),
        }
    }

    /// Give the record back to the caller. The script may have stored the
    /// object, which then keeps a copy.
    pub(crate) fn release(object: &JsObject, context: &mut Context) -> Option<SAMRecord> {
        let host = object.downcast_ref::<Self>()?;
        host.store_arrays(context);
        host.released.set(true);
        let mut record = host.record.borrow_mut();
        let copy = record.clone();
        Some(std::mem::replace(&mut *record, copy))
    }

    /// Store the assignments to elements of the arrays that the script holds.
    fn store_arrays(&self, context: &mut Context) {
        if !self.element_changes || self.released.get() {
            return;
        }
        let mut changed = |array: &GcRefCell<Option<JsObject>>, current: Option<&[u8]>| {
            let array = array.borrow().clone()?;
            let current = current?;
            let mut new = Vec::with_capacity(current.len());
            for index in 0..current.len() {
                let item = array.get(index as u32, context).ok()?;
                new.push(item.to_int8(context).ok()? as u8);
            }
            (new != current).then_some(new)
        };
        let mut record = self.record.borrow_mut();
        if self.bases.borrow().is_some() {
            let new = changed(&self.bases, record.getReadBases());
            if let (Some(new), Some(mut bases)) = (new, record.getReadBasesMut()) {
                bases.copy_from_slice(&new);
            }
        }
        if self.qualities.borrow().is_some() {
            let new = changed(&self.qualities, record.getBaseQualities());
            if let (Some(new), Some(mut qualities)) = (new, record.getBaseQualitiesMut()) {
                qualities.copy_from_slice(&new);
            }
        }
    }

    fn read(&self) -> Ref<'_, SAMRecord> {
        self.record.borrow()
    }

    fn edit(&self) -> RefMut<'_, SAMRecord> {
        self.record.borrow_mut()
    }
    /// Forget the objects that show the old CIGAR.
    fn forget_cigar(&self) {
        *self.cigar.borrow_mut() = None;
        *self.blocks.borrow_mut() = None;
    }
    /// Copy the bases and qualities to the arrays that the script holds,
    /// after the record has changed its own arrays.
    fn refresh_arrays(&self, context: &mut Context) -> JsResult<()> {
        let record = self.read();
        for (array, bytes) in [
            (&self.bases, record.getReadBases()),
            (&self.qualities, record.getBaseQualities()),
        ] {
            let array = array.borrow().clone();
            for (index, byte) in bytes.unwrap_or_default().iter().enumerate() {
                if let Some(array) = &array {
                    array.set(index as u32, i32::from(*byte as i8), true, context)?;
                }
            }
        }
        Ok(())
    }

    fn array(
        cell: &GcRefCell<Option<JsObject>>,
        bytes: Result<Option<Vec<u8>>, SAMRecordError>,
        context: &mut Context,
    ) -> JsResult<JsValue> {
        if let Some(known) = &*cell.borrow() {
            return Ok(known.clone().into());
        }
        let view = bytes
            .map(|bytes| bytes.map(ByteVector))
            .into_script(context)?;
        *cell.borrow_mut() = view.as_object();
        Ok(view)
    }

    fn cigar(&self, context: &mut Context) -> JsResult<JsValue> {
        if let Some(known) = &*self.cigar.borrow() {
            return Ok(known.clone().into());
        }
        let cigar = self.read().getCigarOrNull().map(|cigar| cigar.cloned());
        match cigar {
            Ok(Some(cigar)) => {
                let object = instance(ScriptCigar(cigar), context);
                *self.cigar.borrow_mut() = Some(object.clone());
                Ok(object.into())
            }
            Ok(None) => Ok(JsValue::null()),
            Err(error) => Err(Exception::from(error).throw(context)),
        }
    }

    fn attribute(&self, key: &TagKey, context: &mut Context) -> JsResult<JsValue> {
        let record = self.read();
        let value = match key {
            TagKey::Name(name) => record.getAttribute(name),
            TagKey::Binary(tag) => record.getAttribute(*tag),
        };
        match value {
            Ok(Some(value)) => tag_value(value, context),
            Ok(None) => Ok(JsValue::null()),
            Err(error) => Err(Exception::from(error).throw(context)),
        }
    }

    fn remember(&self, key: &JsValue, value: Option<JsValue>) -> JsValue {
        let mut entries = self.transient.borrow_mut();
        let position = entries
            .iter()
            .position(|(known, _)| java_equals(known, key));
        let before = position.map(|index| entries.swap_remove(index).1);
        if let Some(value) = value {
            entries.push((key.clone(), value));
        }
        before.unwrap_or(JsValue::null())
    }
}

/// Bases of the array getters.
fn owned(bytes: Result<Option<&[u8]>, SAMRecordError>) -> Result<Option<Vec<u8>>, SAMRecordError> {
    bytes.map(|bytes| bytes.map(<[u8]>::to_vec))
}

macro_rules! record_getters {
    ($class:expr, $($name:ident),+ $(,)?) => {
        $($class.getter(stringify!($name), |r, context| {
            let value = r.read().$name();
            value.into_script(context)
        });)+
    };
}
/// Getters whose text borrows from the record.
macro_rules! record_texts {
    ($class:expr, $($name:literal => $getter:ident),+ $(,)?) => {
        $($class.getter($name, |r, context| {
            let value = r.read().$getter().map(|text| text.map(JsString::from));
            value.into_script(context)
        });)+
    };
}
macro_rules! record_setters {
    ($class:expr, $type:ty, $($name:ident),+ $(,)?) => {
        $($class.method(stringify!($name), |r, (value,): ($type,)| {
            r.edit().$name(value);
        });)+
    };
}
macro_rules! typed_attributes {
    ($class:expr, $($name:ident => $convert:expr),+ $(,)?) => {
        $($class.scoped(stringify!($name), |r, (tag,): (TagName,), context| {
            let record = r.read();
            match record.$name(&tag.0) {
                Ok(value) => {
                    let value = value.map($convert).into_script(context)?;
                    lend_value(value, stringify!($name), context)
                }
                Err(error) => Err(Exception::from(error).throw(context)),
            }
        });)+
    };
}

impl JavaClass for Record {
    const CLASS: &'static str = "htsjdk.samtools.SAMRecord";
    const LOCATABLE: bool = true;

    #[allow(deprecated)]
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        record_getters!(
            class,
            getReadNameLength,
            getReadLength,
            getReadString,
            getBaseQualityString,
            getReferenceIndex,
            getMateReferenceIndex,
            getAlignmentStart,
            getAlignmentEnd,
            getUnclippedStart,
            getUnclippedEnd,
            getMateAlignmentStart,
            getInferredInsertSize,
            getMappingQuality,
            getCigarLength,
            getFlags,
            getReadPairedFlag,
            getProperPairFlag,
            getReadUnmappedFlag,
            getMateUnmappedFlag,
            getReadNegativeStrandFlag,
            getMateNegativeStrandFlag,
            getFirstOfPairFlag,
            getSecondOfPairFlag,
            getNotPrimaryAlignmentFlag,
            isSecondaryAlignment,
            getSupplementaryAlignmentFlag,
            getReadFailsVendorQualityCheckFlag,
            getDuplicateReadFlag,
            isSecondaryOrSupplementary,
            getStart,
            getEnd,
            getAttributesBinarySize,
            getSAMString,
        );
        record_texts!(
            class,
            "getReadName" => tryGetReadName,
            "getCigarString" => tryGetCigarString,
        );
        class
            .getter("getPairedReadName", |r, context| {
                if let Err(error) = r.read().tryGetReadName() {
                    return Err(Exception::from(error).throw(context));
                }
                let name = r.read().getPairedReadName();
                name.into_script(context)
            })
            .getter("getReferenceName", |r, context| {
                r.read().getReferenceName().into_script(context)
            })
            .getter("getMateReferenceName", |r, context| {
                r.read().getMateReferenceName().into_script(context)
            })
            .getter("getContig", |r, context| {
                r.read().getContig().into_script(context)
            })
            .getter("getReadBases", |r, context| {
                let bytes = owned(r.read().tryGetReadBases());
                Self::array(&r.bases, bytes, context)
            })
            .getter("getBaseQualities", |r, context| {
                let bytes = owned(r.read().tryGetBaseQualities());
                Self::array(&r.qualities, bytes, context)
            })
            .getter("getOriginalBaseQualities", |r, context| {
                let bytes = r.read().getOriginalBaseQualities();
                bytes
                    .map(|bytes| bytes.map(ByteVector))
                    .into_script(context)
            })
            .getter("getVariableBinaryRepresentation", |r, context| {
                let record = r.read();
                record
                    .getVariableBinaryRepresentation()
                    .map(Bytes)
                    .into_script(context)
            })
            .getter("getCigar", |r, context| r.cigar(context))
            .getter("getAlignmentBlocks", |r, context| {
                if let Some(known) = &*r.blocks.borrow() {
                    return lend(known.clone(), "getAlignmentBlocks", context);
                }
                let blocks = r.read().getAlignmentBlocks().map(<[_]>::to_vec);
                let blocks = match blocks {
                    Ok(blocks) => blocks,
                    Err(error) => return Err(Exception::from(error).throw(context)),
                };
                let items = blocks
                    .into_iter()
                    .map(|block| instance(Block(block), context).into())
                    .collect();
                let object = fixed_list(items, context);
                *r.blocks.borrow_mut() = Some(object.clone());
                lend(object, "getAlignmentBlocks", context)
            })
            .getter("getSAMFlags", |r, context| {
                let flags = r.read().getFlags();
                let set = SAMFlag::values()
                    .iter()
                    .filter(|flag| flag.isSet(flags))
                    .map(|flag| Constant(*flag))
                    .collect::<Vec<_>>();
                JavaSet::changeable(set, context)
            })
            .getter("getHeader", |r, context| {
                let header = r.read().sharedHeader().cloned();
                Ok(header.map_or(JsValue::null(), |header| {
                    header_object(&header, context).into()
                }))
            })
            .getter("getReadGroup", |r, context| {
                let record = r.read();
                let id = match record.getReadGroup() {
                    Ok(group) => group.map(|group| group.getId().map(str::to_owned)),
                    Err(error) => return Err(Exception::from(error).throw(context)),
                };
                match (id, record.sharedHeader()) {
                    (Some(id), Some(header)) => {
                        let object = header_object(header, context);
                        let header = object.downcast_ref::<Header>();
                        header.map_or(Ok(JsValue::null()), |header| {
                            header.group(id.as_deref(), context)
                        })
                    }
                    _ => Ok(JsValue::null()),
                }
            })
            .getter("getValidationStringency", |r, context| {
                let policy = r.read().getValidationStringency();
                Constant(policy).into_script(context)
            })
            .getter("getFileSource", |r, _| {
                if r.read().getFileSource().is_none() {
                    return Ok(JsValue::null());
                }
                Err(stop_unavailable("SAMRecord.getFileSource"))
            })
            .getter("getAttributes", |r, context| {
                let attributes = r.read().getAttributes();
                let attributes = match attributes {
                    Ok(attributes) => attributes,
                    Err(error) => return Err(Exception::from(error).throw(context)),
                };
                let items = attributes
                    .into_iter()
                    .map(|entry| {
                        let value = tag_value(&entry.value, context)?;
                        let tag = entry.tag;
                        Ok(instance(TagAndValue { tag, value }, context).into())
                    })
                    .collect::<JsResult<Vec<_>>>()?;
                Ok(list(items, context).into())
            })
            .scoped("getAttribute", |r, (key,): (TagKey,), context| {
                r.attribute(&key, context)
            })
            .method("hasAttribute", |r, (tag,): (TagName,)| {
                r.read().hasAttribute(&tag.0)
            })
            .method("isUnsignedArrayAttribute", |r, (tag,): (TagName,)| {
                r.read().isUnsignedArrayAttribute(&tag.0)
            })
            .method(
                "getUnsignedIntegerAttribute",
                |r, (key,): (TagKey,)| match key {
                    TagKey::Name(name) => r.read().getUnsignedIntegerAttribute(&name),
                    TagKey::Binary(tag) => r.read().getUnsignedIntegerAttribute(tag),
                },
            )
            .method(
                "getReferencePositionAtReadPosition",
                |r, (position,): (i32,)| r.read().getReferencePositionAtReadPosition(position),
            )
            .method(
                "getReadPositionAtReferencePosition",
                |r, (position, last): (i32, Omittable<bool>)| {
                    r.read().getReadPositionAtReferencePositionWithDeletion(
                        position,
                        last.0.unwrap_or(false),
                    )
                },
            )
            .scoped("validateCigar", |r, (number,): (i64,), context| {
                let errors = r.read().validateCigar(number);
                match errors {
                    Ok(errors) => problems(errors, context),
                    Err(error) => Err(Exception::from(error).throw(context)),
                }
            })
            .scoped("isValid", |r, (first,): (Omittable<bool>,), context| {
                let errors = r.read().isValidFirstOnly(first.0.unwrap_or(false));
                match errors {
                    Ok(errors) => problems(errors, context),
                    Err(error) => Err(Exception::from(error).throw(context)),
                }
            })
            .method(
                "computeIndexingBinIfAbsent",
                |_, (other,): (Instance<Self>,)| {
                    Ok::<_, Exception>(other.required()?.read().computeIndexingBin()?)
                },
            )
            .method("clone", |r, ()| {
                New(Self::new(r.read().clone(), r.element_changes))
            })
            .method("deepCopy", |r, ()| {
                r.read()
                    .deepCopy()
                    .map(|copy| New(Self::new(copy, r.element_changes)))
            })
            .method("getTransientAttribute", |r, (key,): (JsValue,)| {
                let entries = r.transient.borrow();
                entries
                    .iter()
                    .find(|(known, _)| java_equals(known, &key))
                    .map(|(_, value)| value.clone())
            })
            .method(
                "setTransientAttribute",
                |r, (key, value): (JsValue, JsValue)| r.remember(&key, Some(value)),
            )
            .method("removeTransientAttribute", |r, (key,): (JsValue,)| {
                r.remember(&key, None)
            });
        typed_attributes!(
            class,
            getIntegerAttribute => |v: i32| v,
            getShortAttribute => |v: i16| i32::from(v),
            getByteAttribute => |v: i8| i32::from(v),
            getStringAttribute => |v: &str| JsString::from(v),
            getCharacterAttribute => Character,
            getFloatAttribute => |v: f32| v,
            getByteArrayAttribute => |v: &SAMTagArray<u8>| ByteVector(v.toVec()),
            getUnsignedByteArrayAttribute => |v: &SAMTagArray<u8>| ByteVector(v.toVec()),
            getSignedByteArrayAttribute => |v: &SAMTagArray<u8>| ByteVector(v.toVec()),
            getUnsignedShortArrayAttribute => |v: &SAMTagArray<i16>| v.toVec(),
            getSignedShortArrayAttribute => |v: &SAMTagArray<i16>| v.toVec(),
            getUnsignedIntArrayAttribute => |v: &SAMTagArray<i32>| v.toVec(),
            getSignedIntArrayAttribute => |v: &SAMTagArray<i32>| v.toVec(),
            getFloatArrayAttribute => |v: &SAMTagArray<f32>| v.toVec(),
        );
        super::locatable::describe(class);
        Self::describe_setters(class);
    }

    fn before_call(&self, method: &str, context: &mut Context) -> JsResult<()> {
        if self.released.get() {
            let changes = (method.starts_with("set") && method != "setTransientAttribute")
                || matches!(method, "clearAttributes" | "reverseComplement");
            if changes {
                // In Java this can still change what the caller writes.
                return Err(stop_unavailable("Changing the record of an earlier call"));
            }
        }
        self.store_arrays(context);
        Ok(())
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.read().toString()?))
    }
    fn same(&self, other: &Self) -> bool {
        self.read().equals(&other.read()).unwrap_or(false)
    }
    fn hash(&self) -> Option<i32> {
        self.read().hashCode().ok()
    }
}

/// An owned byte[].
struct ByteVector(Vec<u8>);
impl IntoScript for ByteVector {
    fn into_script(self, context: &mut Context) -> JsResult<JsValue> {
        Bytes(&self.0).into_script(context)
    }
}

/// A byte[] argument.
struct ByteArgument(Option<Vec<u8>>);
impl Argument for ByteArgument {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        bytes_of(value, context).map(Self)
    }
}

impl Record {
    #[allow(deprecated)]
    fn describe_setters(class: &mut ClassBuilder<'_, Self>) {
        record_setters!(
            class,
            i32,
            setMappingQuality,
            setAlignmentStart,
            setMateAlignmentStart,
            setInferredInsertSize,
            setFlags,
        );
        record_setters!(
            class,
            bool,
            setReadPairedFlag,
            setProperPairFlag,
            setReadUnmappedFlag,
            setMateUnmappedFlag,
            setReadNegativeStrandFlag,
            setMateNegativeStrandFlag,
            setFirstOfPairFlag,
            setSecondOfPairFlag,
            setNotPrimaryAlignmentFlag,
            setSecondaryAlignment,
            setSupplementaryAlignmentFlag,
            setReadFailsVendorQualityCheckFlag,
            setDuplicateReadFlag,
        );
        class
            .method("setReadUmappedFlag", |r, (value,): (bool,)| {
                r.edit().setReadUnmappedFlag(value);
            })
            .method("setReadName", |r, (name,): (Text,)| {
                r.edit().setReadName(name.as_deref());
            })
            .method("setReadString", |r, (bases,): (Text,)| {
                *r.bases.borrow_mut() = None;
                r.edit().setReadString(bases.as_deref());
            })
            .method("setBaseQualityString", |r, (text,): (Text,)| {
                *r.qualities.borrow_mut() = None;
                r.edit().setBaseQualityString(text.as_deref())
            })
            .scoped("setReadBases", |r, (value,): (JsValue,), context| {
                r.edit().setReadBasesArray(bytes_of(&value, context)?);
                *r.bases.borrow_mut() = java_bytes(&value);
                Ok(JsValue::null())
            })
            .scoped("setBaseQualities", |r, (value,): (JsValue,), context| {
                r.edit().setBaseQualitiesArray(bytes_of(&value, context)?);
                *r.qualities.borrow_mut() = java_bytes(&value);
                Ok(JsValue::null())
            })
            .method(
                "setOriginalBaseQualities",
                |r, (qualities,): (ByteArgument,)| {
                    r.edit().setOriginalBaseQualities(qualities.0.as_deref())
                },
            )
            .method("setReferenceName", |r, (name,): (Text,)| {
                r.edit().setReferenceName(name.as_deref())
            })
            .method("setMateReferenceName", |r, (name,): (Text,)| {
                r.edit().setMateReferenceName(name.as_deref())
            })
            .method("setReferenceIndex", |r, (index,): (i32,)| {
                r.edit().setReferenceIndex(index)
            })
            .method("setMateReferenceIndex", |r, (index,): (i32,)| {
                r.edit().setMateReferenceIndex(index)
            })
            .method("setCigarString", |r, (text,): (Text,)| {
                r.forget_cigar();
                r.edit().setCigarString(text.as_deref());
            })
            .method("setCigar", |r, (cigar,): (Instance<ScriptCigar>,)| {
                let cigar = cigar.get().map(|cigar| cigar.0.clone());
                r.forget_cigar();
                r.edit().setCigar(cigar);
            })
            .method("clearAttributes", |r, ()| r.edit().tryClearAttributes())
            .scoped(
                "setAttribute",
                |r, (tag, value): (TagName, JsValue), context| {
                    lend_value(
                        value.clone(),
                        "an array that setAttribute has stored",
                        context,
                    )?;
                    let value = attribute_value(&tag.0, &value, context)?;
                    let result = r.edit().setAttribute(&tag.0, value);
                    result.into_script(context)
                },
            )
            .scoped(
                "setUnsignedArrayAttribute",
                |r, (tag, value): (TagName, JsValue), context| {
                    lend_value(
                        value.clone(),
                        "an array that setAttribute has stored",
                        context,
                    )?;
                    let Some(value) = attribute_value(&tag.0, &value, context)? else {
                        return Err(Exception::argument(format!(
                            "Non-array passed to setUnsignedArrayAttribute for tag {}",
                            tag.0
                        ))
                        .throw(context));
                    };
                    let result = r.edit().setUnsignedArrayAttribute(&tag.0, value);
                    result.into_script(context)
                },
            )
            .method(
                "setValidationStringency",
                |r, (policy,): (Instance<Constant<ValidationStringency>>,)| {
                    let policy = policy.required()?.0;
                    r.edit().setValidationStringency(policy);
                    Ok::<_, Exception>(())
                },
            )
            .method("setHeader", |r, (header,): (Instance<Header>,)| {
                let header = header.get().map(|header| Arc::clone(&header.header));
                r.edit().setHeader(header)
            })
            .method("setHeaderStrict", |r, (header,): (Instance<Header>,)| {
                let header = header.get().map(|header| Arc::clone(&header.header));
                r.edit().setHeaderStrict(header)
            })
            .scoped(
                "reverseComplement",
                |r, arguments: (Omittable<JsValue>, Omittable<Names>, Omittable<bool>), context| {
                    let inplace = match arguments {
                        (_, Omittable(Some(_)), _) => {
                            return Err(stop_unavailable("reverseComplement with lists of tags"))
                        }
                        (Omittable(inplace), ..) => inplace.is_some_and(|value| value.to_boolean()),
                    };
                    let result = r.edit().reverseComplementInPlace(inplace);
                    if inplace {
                        r.refresh_arrays(context)?;
                    } else {
                        *r.bases.borrow_mut() = None;
                        *r.qualities.borrow_mut() = None;
                    }
                    result.into_script(context)
                },
            )
            .scoped("setFileSource", |r, (source,): (JsValue,), _| {
                if !source.is_null() {
                    return Err(stop_unavailable("SAMRecord.setFileSource"));
                }
                r.edit().setFileSource(None);
                Ok(JsValue::null())
            });
    }
}
