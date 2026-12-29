//! java.util collections, enums and iterators as a script sees them.
//!
//! A Java List is a script array with the methods of java.util.List, which
//! gives it the element access and the length property that Nashorn offers.
//! A Map answers property reads with its entries.

use super::host::{
    argument, array_length, class_of, define, define_getter, define_method, identity, instance,
    is_array, java_array, java_equals, java_type, not_a_script_object, stop_unavailable,
    type_error, unique, uses, Argument, ClassBuilder, ClassInfo, Exception, Instance, IntoScript,
    JavaClass, New, Raw, Text,
};
use super::primitives::{double_hash, java_hash};
use crate::htsjdk::samtools::util::java17_decimal::doubleToString;
use boa_engine::{
    js_string,
    object::builtins::JsArray,
    property::{PropertyDescriptor, PropertyKey},
    Context, JsData, JsObject, JsResult, JsString, JsSymbol, JsValue, NativeFunction,
};
use boa_gc::{Finalize, Trace};
use java_behavior::hash_map::JavaHashMap;
use std::{cell::Cell, rc::Rc};

// --------------------------------------------------------------------- enums

/// A constant of a Java enum.
pub(crate) trait JavaEnum: Copy + PartialEq + 'static {
    const CLASS: &'static str;
    fn constant(self) -> &'static str;
    fn position(self) -> i32;
    /// Enum.toString, where a class overrides it.
    fn display(self) -> String {
        self.constant().to_owned()
    }
    /// Methods other than those of java.lang.Enum.
    fn describe(_class: &mut ClassBuilder<'_, Constant<Self>>) {}
}

#[derive(Trace, Finalize, JsData)]
pub(crate) struct Constant<E: JavaEnum>(#[unsafe_ignore_trace] pub(crate) E);

/// Every enum constant is one object, so that == works as in Java.
impl<E: JavaEnum> IntoScript for Constant<E> {
    fn into_script(self, context: &mut Context) -> JsResult<JsValue> {
        let object = unique(self.0, context, |context| instance(self, context));
        Ok(object.into())
    }
}

impl<E: JavaEnum> JavaClass for Constant<E> {
    const CLASS: &'static str = E::CLASS;
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("name", |e, ()| e.0.constant())
            .method("ordinal", |e, ()| e.0.position())
            .method("compareTo", |e, (other,): (Instance<Self>,)| {
                other
                    .required()
                    .map(|other| e.0.position() - other.0.position())
            })
            .scoped("getDeclaringClass", |_, (), context| {
                Ok(java_type(E::CLASS, context).into())
            });
        E::describe(class);
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.0.display()))
    }
}

/// Enums whose text is the name of the constant.
macro_rules! enums {
    ($($type:ty => $class:literal),+ $(,)?) => {$(
        impl JavaEnum for $type {
            const CLASS: &'static str = $class;
            fn constant(self) -> &'static str {
                self.name()
            }
            fn position(self) -> i32 {
                self.ordinal()
            }
        }
    )+};
}
pub(crate) use enums;

// ------------------------------------------------------ elements of anything

pub(super) fn indexed_elements(object: &JsObject, context: &mut Context) -> JsResult<Vec<JsValue>> {
    let length = object
        .get(js_string!("length"), context)?
        .to_length(context)?;
    (0..length as u32)
        .map(|index| object.get(index, context))
        .collect()
}

/// The elements of a Java collection, a Java array or a script array.
pub(crate) fn elements(value: &JsValue, context: &mut Context) -> JsResult<Option<Vec<JsValue>>> {
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    if is_array(&object) {
        return indexed_elements(&object, context).map(Some);
    }
    match class_of(&object) {
        Some(class) => (class.elements)(&object, context),
        None => Ok(None),
    }
}

/// A Collection argument.
pub(crate) struct Items(pub(crate) Vec<JsValue>);
impl Argument for Items {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        if value.is_null_or_undefined() {
            return Err(Exception::without_message("java.lang.NullPointerException").throw(context));
        }
        match elements(value, context)? {
            Some(items) => Ok(Self(items)),
            None => Err(Exception::cast(value, "java.util.Collection").throw(context)),
        }
    }
}

/// A Collection of strings. A null element stays null.
pub(crate) struct Names(pub(crate) Vec<Option<String>>);
impl Argument for Names {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        let Items(items) = Items::read(value, context)?;
        items
            .iter()
            .map(|item| Text::read(item, context).map(|text| text.0))
            .collect::<JsResult<_>>()
            .map(Self)
    }
}

/// A Set of strings in its iteration order. Nashorn doesn't convert a script
/// array to a Set.
pub(crate) struct NameSet(pub(crate) Vec<String>);
impl Argument for NameSet {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        let set = value.as_object().filter(|object| object.is::<JavaSet>());
        if set.is_none() {
            return Err(Exception::cast(value, "java.util.Set").throw(context));
        }
        Names::read(value, context).map(|names| Self(names.0.into_iter().flatten().collect()))
    }
}

/// Positions of the keys of a java.util.HashMap in its iteration order. The keys
/// are put in the given order into a map with the given initial capacity.
pub(crate) fn hash_order(keys: &[Option<&str>], capacity: usize) -> Vec<usize> {
    let mut map = i32::try_from(capacity)
        .ok()
        .and_then(|capacity| JavaHashMap::with_initial_capacity(capacity).ok())
        .expect("the capacity is a number of names");
    for (index, &key) in keys.iter().enumerate() {
        map.put(key, index);
    }
    map.into_iter().map(|(_, index)| index).collect()
}

// ---------------------------------------------------------------- java.util.List

/// Whether a script can change a List.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    /// An ArrayList that Java has made for the caller.
    Modifiable,
    /// A List that rejects changes.
    Fixed,
    /// A List whose changes would change the record in Java.
    Live,
}

/// The kinds of Lists that need a prototype of their own.
#[derive(Clone, Copy, PartialEq, Eq)]
struct ListClass {
    access: Access,
    /// The elements are of the class Double, which has a text of its own.
    doubles: bool,
}

/// java.util.ArrayList with the given elements.
pub(crate) fn list(items: Vec<JsValue>, context: &mut Context) -> JsObject {
    make_list(items, Access::Modifiable, false, context)
}
/// java.util.ArrayList<Double>.
pub(crate) fn double_list(items: Vec<Option<f64>>, context: &mut Context) -> JsObject {
    let items = items
        .into_iter()
        .map(|item| item.map_or(JsValue::null(), JsValue::from))
        .collect();
    make_list(items, Access::Modifiable, true, context)
}
/// A List of the record itself. A change stops the script, because it wouldn't
/// reach the record. The caller has to `lend` it.
pub(crate) fn live_list(items: Vec<JsValue>, context: &mut Context) -> JsObject {
    make_list(items, Access::Live, false, context)
}
/// A List<Double> of the record itself.
pub(crate) fn live_doubles(items: &[f64], context: &mut Context) -> JsObject {
    let items = items.iter().copied().map(JsValue::from).collect();
    make_list(items, Access::Live, true, context)
}
/// A List that rejects changes. The caller has to `lend` it as well, because
/// an assignment to an element doesn't call a method.
pub(crate) fn fixed_list(items: Vec<JsValue>, context: &mut Context) -> JsObject {
    make_list(items, Access::Fixed, false, context)
}
fn make_list(
    items: Vec<JsValue>,
    access: Access,
    doubles: bool,
    context: &mut Context,
) -> JsObject {
    let class = ListClass { access, doubles };
    let prototype = unique(class, context, |context| list_prototype(class, context));
    let array: JsObject = JsArray::from_iter(items, context).into();
    array.set_prototype(Some(prototype));
    fix_size(&array, context);
    array
}

/// Make the length of a Java array or List constant and refuse new properties,
/// so that an assignment in the script can only replace an element.
pub(super) fn fix_size(array: &JsObject, context: &mut Context) {
    if !uses(context).property_changes {
        return;
    }
    let reflect = context.intrinsics().objects().reflect();
    let function = reflect.get(js_string!("preventExtensions"), context);
    if let Some(function) = function.ok().and_then(|function| function.as_callable()) {
        // This can't fail for an array.
        let _ = function.call(&JsValue::undefined(), &[array.clone().into()], context);
    }
    if !array.is_array() {
        // A typed array has no property for its length.
        return;
    }
    if let Ok(length) = array.get(js_string!("length"), context) {
        set_length(array, length);
    }
}
fn set_length(array: &JsObject, length: JsValue) {
    array.insert_property(
        js_string!("length"),
        PropertyDescriptor::builder()
            .value(length)
            .writable(false)
            .enumerable(false)
            .configurable(false),
    );
}

/// Convert each item and collect the results in a List.
pub(crate) fn list_of<T: IntoScript>(
    items: impl IntoIterator<Item = T>,
    context: &mut Context,
) -> JsResult<JsValue> {
    let items = items
        .into_iter()
        .map(|item| item.into_script(context))
        .collect::<JsResult<Vec<_>>>()?;
    Ok(list(items, context).into())
}

/// A Java array of objects.
pub(crate) fn java_objects(items: Vec<JsValue>, context: &mut Context) -> JsResult<JsValue> {
    let name = "[Ljava.lang.Object;";
    Ok(java_array(name, items.into_iter(), context)?.into())
}

/// An array of the script.
pub(crate) fn object_array(items: Vec<JsValue>, context: &mut Context) -> JsValue {
    JsArray::from_iter(items, context).into()
}

fn this_elements(this: &JsValue, context: &mut Context) -> JsResult<Vec<JsValue>> {
    match elements(this, context)? {
        Some(items) => Ok(items),
        None => Err(Exception::cast(this, "java.util.Collection").throw(context)),
    }
}

fn contains(items: &[JsValue], value: &JsValue) -> bool {
    items.iter().any(|item| java_equals(value, item))
}

/// Text of a collection: [a, b].
fn joined(items: &[JsValue], context: &mut Context) -> JsResult<String> {
    let mut text = String::from("[");
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        text.push_str(&item.to_string(context)?.to_std_string_lossy());
    }
    text.push(']');
    Ok(text)
}

/// Methods of java.util.Collection and Iterable that only read.
const COLLECTION: &[(&str, Raw)] = &[
    ("size", |this, _, context| {
        Ok((this_elements(this, context)?.len() as i32).into())
    }),
    ("isEmpty", |this, _, context| {
        Ok(this_elements(this, context)?.is_empty().into())
    }),
    ("contains", |this, values, context| {
        Ok(contains(&this_elements(this, context)?, &argument(values, 0)).into())
    }),
    ("containsAll", |this, values, context| {
        let items = this_elements(this, context)?;
        let Items(wanted) = Argument::read(&argument(values, 0), context)?;
        Ok(wanted.iter().all(|value| contains(&items, value)).into())
    }),
    ("toArray", |this, _, context| {
        let items = this_elements(this, context)?;
        java_objects(items, context)
    }),
    ("iterator", |this, _, context| {
        let items = this_elements(this, context)?;
        New(JavaIterator::new(items)).into_script(context)
    }),
    ("forEach", |this, values, context| {
        let action = callback(&argument(values, 0))?;
        for item in this_elements(this, context)? {
            action.call(&JsValue::undefined(), &[item], context)?;
        }
        Ok(JsValue::null())
    }),
    ("stream", |this, _, context| {
        let items = this_elements(this, context)?;
        super::stream::stream(items, context)
    }),
];

/// Methods of java.util.List that only read.
const LIST: &[(&str, Raw)] = &[
    ("get", |this, values, context| {
        let index: i32 = Argument::read(&argument(values, 0), context)?;
        element_at(this, index, context)
    }),
    ("indexOf", |this, values, context| {
        let wanted = argument(values, 0);
        let items = this_elements(this, context)?;
        Ok(items
            .iter()
            .position(|item| java_equals(&wanted, item))
            .map_or(-1, |index| index as i32)
            .into())
    }),
    ("lastIndexOf", |this, values, context| {
        let wanted = argument(values, 0);
        let items = this_elements(this, context)?;
        Ok(items
            .iter()
            .rposition(|item| java_equals(&wanted, item))
            .map_or(-1, |index| index as i32)
            .into())
    }),
    ("subList", |this, values, context| {
        let items = this_elements(this, context)?;
        let from: i32 = Argument::read(&argument(values, 0), context)?;
        let to: i32 = Argument::read(&argument(values, 1), context)?;
        let message = if from < 0 {
            format!("fromIndex = {from}")
        } else if to > items.len() as i32 {
            format!("toIndex = {to}")
        } else if from > to {
            return Err(
                Exception::argument(format!("fromIndex({from}) > toIndex({to})")).throw(context),
            );
        } else {
            let part = items[from as usize..to as usize].to_vec();
            return Ok(list(part, context).into());
        };
        Err(Exception::new("java.lang.IndexOutOfBoundsException", message).throw(context))
    }),
];

fn element_at(this: &JsValue, index: i32, context: &mut Context) -> JsResult<JsValue> {
    let Some(array) = this.as_object().filter(JsObject::is_array) else {
        return Err(Exception::cast(this, "java.util.List").throw(context));
    };
    let length = list_length(&array, context)?;
    if index < 0 || index as usize >= length {
        return Err(Exception::bounds(index, length).throw(context));
    }
    array.get(index, context)
}
fn list_length(array: &JsObject, context: &mut Context) -> JsResult<usize> {
    Ok(array
        .get(js_string!("length"), context)?
        .to_length(context)? as usize)
}

/// Methods of java.util.List that change it.
const LIST_CHANGES: &[(&str, Raw)] = &[
    ("add", |this, values, context| {
        let mut items = this_elements(this, context)?;
        if values.len() == 2 {
            let index: i32 = Argument::read(&values[0], context)?;
            if index < 0 || index as usize > items.len() {
                return Err(Exception::new(
                    "java.lang.IndexOutOfBoundsException",
                    format!("Index: {index}, Size: {}", items.len()),
                )
                .throw(context));
            }
            items.insert(index as usize, values[1].clone());
            replace(this, items, context)?;
            return Ok(JsValue::null());
        }
        items.push(argument(values, 0));
        replace(this, items, context)?;
        Ok(true.into())
    }),
    ("addAll", |this, values, context| {
        let mut items = this_elements(this, context)?;
        let Items(more) = Argument::read(&argument(values, 0), context)?;
        let changed = !more.is_empty();
        items.extend(more);
        replace(this, items, context)?;
        Ok(changed.into())
    }),
    ("set", |this, values, context| {
        let index: i32 = Argument::read(&argument(values, 0), context)?;
        let before = element_at(this, index, context)?;
        let mut items = this_elements(this, context)?;
        items[index as usize] = argument(values, 1);
        replace(this, items, context)?;
        Ok(before)
    }),
    ("remove", |this, values, context| {
        let wanted = argument(values, 0);
        let mut items = this_elements(this, context)?;
        if wanted.is_number() {
            let index: i32 = Argument::read(&wanted, context)?;
            let before = element_at(this, index, context)?;
            items.remove(index as usize);
            replace(this, items, context)?;
            return Ok(before);
        }
        let position = items.iter().position(|item| java_equals(&wanted, item));
        if let Some(index) = position {
            items.remove(index);
            replace(this, items, context)?;
        }
        Ok(position.is_some().into())
    }),
    ("clear", |this, _, context| {
        replace(this, Vec::new(), context)?;
        Ok(JsValue::null())
    }),
    ("sort", |this, values, context| {
        let comparator = argument(values, 0);
        let comparator = if comparator.is_null() {
            None
        } else {
            Some(callback(&comparator)?)
        };
        let items = this_elements(this, context)?;
        let items = super::stream::sorted(items, comparator.as_ref(), context)?;
        replace(this, items, context)?;
        Ok(JsValue::null())
    }),
    ("removeIf", |this, values, context| {
        let test = callback(&argument(values, 0))?;
        retain(this, context, |item, context| {
            let found = test.call(&JsValue::undefined(), std::slice::from_ref(item), context)?;
            Ok(!found.to_boolean())
        })
    }),
    ("removeAll", |this, values, context| {
        let Items(other) = Argument::read(&argument(values, 0), context)?;
        retain(this, context, |item, _| Ok(!contains(&other, item)))
    }),
    ("retainAll", |this, values, context| {
        let Items(other) = Argument::read(&argument(values, 0), context)?;
        retain(this, context, |item, _| Ok(contains(&other, item)))
    }),
];

/// Keep the elements that pass a test, and tell whether the List has changed.
fn retain(
    this: &JsValue,
    context: &mut Context,
    test: impl Fn(&JsValue, &mut Context) -> JsResult<bool>,
) -> JsResult<JsValue> {
    let items = this_elements(this, context)?;
    let count = items.len();
    let mut kept = Vec::with_capacity(count);
    for item in items {
        if test(&item, context)? {
            kept.push(item);
        }
    }
    let changed = kept.len() != count;
    replace(this, kept, context)?;
    Ok(changed.into())
}

/// Give a List other elements. This writes past the checks of an assignment
/// in the script, which can't change the length.
fn replace(this: &JsValue, items: Vec<JsValue>, context: &mut Context) -> JsResult<()> {
    let Some(array) = this.as_object() else {
        return Ok(());
    };
    let before = list_length(&array, context)?;
    let length = items.len();
    let rest = (length..before).map(|_| JsValue::undefined());
    for (index, item) in items.into_iter().chain(rest).enumerate() {
        array.insert_property(
            index as u32,
            PropertyDescriptor::builder()
                .value(item)
                .writable(true)
                .enumerable(true)
                .configurable(true),
        );
    }
    set_length(&array, (length as i32).into());
    Ok(())
}

const REJECTED: Raw = |_, _, context| {
    Err(Exception::without_message("java.lang.UnsupportedOperationException").throw(context))
};

const DETACHED: Raw = |_, _, _| Err(stop_unavailable("Changing a collection of the record"));

fn list_prototype(class: ListClass, context: &mut Context) -> JsObject {
    let ListClass { access, doubles } = class;
    let info = ClassInfo {
        name: match access {
            Access::Modifiable | Access::Live => "java.util.ArrayList",
            Access::Fixed => "java.util.Collections$UnmodifiableRandomAccessList",
        },
        indexed: true,
        locatable: false,
        same: |_, _| false,
        elements: |object, context| indexed_elements(object, context).map(Some),
    };
    let object = info.prototype();
    for (name, function) in COLLECTION.iter().chain(LIST) {
        define_method(&object, name, *function, context);
    }
    // The length of the array is known without reading the elements.
    define_method(
        &object,
        "size",
        |this, _, context| match this.as_object() {
            Some(array) => Ok((list_length(&array, context)? as i32).into()),
            None => Err(Exception::cast(this, "java.util.List").throw(context)),
        },
        context,
    );
    for (name, function) in LIST_CHANGES {
        define_method(
            &object,
            name,
            match access {
                Access::Modifiable => *function,
                Access::Fixed => REJECTED,
                Access::Live => DETACHED,
            },
            context,
        );
    }
    common_methods(&object, info.name, context);
    define_method(&object, "hashCode", LIST_HASH, context);
    if doubles {
        define_method(&object, "toString", DOUBLES_TEXT, context);
        define_method(&object, "hashCode", DOUBLES_HASH, context);
    }
    define_method(
        &object,
        "equals",
        |this, values, context| {
            // An array of the script isn't a List for Java.
            let other = argument(values, 0);
            let list = other.as_object().and_then(|other| class_of(&other));
            if !list.is_some_and(|class| class.indexed) {
                return Ok(false.into());
            }
            let mine = this_elements(this, context)?;
            Ok(elements(&other, context)?
                .is_some_and(|other| {
                    mine.len() == other.len()
                        && mine.iter().zip(&other).all(|(a, b)| java_equals(a, b))
                })
                .into())
        },
        context,
    );
    object
}

/// List.hashCode.
const LIST_HASH: Raw = |this, _, context| {
    let mut hash = 1i32;
    for item in this_elements(this, context)? {
        let item = java_hash(&item, context)?;
        hash = hash.wrapping_mul(31).wrapping_add(item);
    }
    Ok(hash.into())
};

/// Set.hashCode.
const SET_HASH: Raw = |this, _, context| {
    let mut hash = 0i32;
    for item in this_elements(this, context)? {
        hash = hash.wrapping_add(java_hash(&item, context)?);
    }
    Ok(hash.into())
};

/// toString and hashCode of a List<Double>.
const DOUBLES_TEXT: Raw = |this, _, context| {
    let mut texts = Vec::new();
    for item in this_elements(this, context)? {
        texts.push(match item.as_number() {
            Some(number) => doubleToString(number),
            None => item.to_string(context)?.to_std_string_lossy(),
        });
    }
    format!("[{}]", texts.join(", ")).into_script(context)
};
const DOUBLES_HASH: Raw = |this, _, context| {
    let mut hash = 1i32;
    for item in this_elements(this, context)? {
        let item = match item.as_number() {
            Some(number) => double_hash(number),
            None => java_hash(&item, context)?,
        };
        hash = hash.wrapping_mul(31).wrapping_add(item);
    }
    Ok(hash.into())
};

/// The prototype of a Java array of numbers. Object offers it little.
pub(super) fn array_prototype(name: &'static str, context: &mut Context) -> JsObject {
    let info = ClassInfo {
        name,
        indexed: true,
        locatable: false,
        same: |_, _| false,
        elements: |object, context| indexed_elements(object, context).map(Some),
    };
    let object = info.prototype();
    define_method(&object, "getClass", GET_CLASS, context);
    define_method(
        &object,
        "toString",
        |this, _, context| format!("{}@0", class_name(this)).into_script(context),
        context,
    );
    define_method(
        &object,
        "equals",
        |this, values, _| Ok(this.strict_equals(&argument(values, 0)).into()),
        context,
    );
    define_method(
        &object,
        "hashCode",
        |this, _, _| {
            let hash = this.as_object().map_or(0, |object| identity(&object));
            Ok((hash as i32).into())
        },
        context,
    );
    // A typed array gets its length from the prototype.
    let length = NativeFunction::from_fn_ptr(|this, _, context| match this.as_object() {
        Some(array) => Ok((array_length(&array, context)? as i32).into()),
        None => Ok(JsValue::undefined()),
    });
    define_getter(&object, "length", length.to_js_function(context.realm()));
    sequence_methods(&object, name, context);
    object
}

/// What the functions of ECMAScript make of a Java array or List.
fn sequence_methods(object: &JsObject, class: &str, context: &mut Context) {
    not_a_script_object(object, class, context);
    define_spread(object, context);
}

/// Array.prototype.concat adds the elements, but an empty List as it is.
pub(super) fn define_spread(object: &JsObject, context: &mut Context) {
    let spreads = NativeFunction::from_fn_ptr(|this, _, context| match this.as_object() {
        Some(array) => {
            let length = array.get(js_string!("length"), context)?;
            Ok((length.to_length(context)? > 0).into())
        }
        None => Ok(false.into()),
    });
    object.insert_property(
        JsSymbol::is_concat_spreadable(),
        PropertyDescriptor::builder()
            .get(spreads.to_js_function(context.realm()))
            .enumerable(false)
            .configurable(true),
    );
}
fn class_name(value: &JsValue) -> &'static str {
    value
        .as_object()
        .and_then(|object| class_of(&object))
        .map_or("java.lang.Object", |class| class.name)
}
const GET_CLASS: Raw = |this, _, context| Ok(java_type(class_name(this), context).into());

/// toString, getClass and the properties of any collection.
fn common_methods(object: &JsObject, class: &str, context: &mut Context) {
    define_method(
        object,
        "toString",
        |this, _, context| {
            let items = this_elements(this, context)?;
            joined(&items, context)?.into_script(context)
        },
        context,
    );
    define_method(object, "getClass", GET_CLASS, context);
    sequence_methods(object, class, context);
    for (property, method) in [("empty", "isEmpty"), ("class", "getClass")] {
        let getter = object.get(JsString::from(method), context);
        if let Some(getter) = getter.ok().and_then(|getter| getter.as_function()) {
            define_getter(object, property, getter);
        }
    }
}

pub(crate) fn callback(value: &JsValue) -> JsResult<JsObject> {
    value
        .as_callable()
        .ok_or_else(|| type_error("The argument has to be a function"))
}

// ------------------------------------------------ other read-only collections

impl<T: JavaClass> ClassBuilder<'_, T> {
    /// The reading methods of a class that implements java.util.List.
    pub(crate) fn collection_methods(&mut self) {
        for (name, function) in COLLECTION.iter().chain(LIST) {
            self.function(name, NativeFunction::from_fn_ptr(*function));
        }
    }
}

/// A Set, or another Collection without positions.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct JavaSet {
    items: Vec<JsValue>,
    /// The class in Java rejects changes.
    fixed: bool,
}
impl JavaSet {
    /// The caller gives the elements in the iteration order of the Java class.
    pub(crate) fn new(items: Vec<JsValue>) -> New<Self> {
        New(Self { items, fixed: true })
    }
    /// A set that a script can change in Java. Here a change stops it.
    pub(crate) fn changeable<T: IntoScript>(
        items: impl IntoIterator<Item = T>,
        context: &mut Context,
    ) -> JsResult<JsValue> {
        let items = items
            .into_iter()
            .map(|item| item.into_script(context))
            .collect::<JsResult<Vec<_>>>()?;
        New(Self {
            items,
            fixed: false,
        })
        .into_script(context)
    }
    pub(crate) fn of<T: IntoScript>(
        items: impl IntoIterator<Item = T>,
        context: &mut Context,
    ) -> JsResult<JsValue> {
        let items = items
            .into_iter()
            .map(|item| item.into_script(context))
            .collect::<JsResult<Vec<_>>>()?;
        Self::new(items).into_script(context)
    }
}
impl JavaClass for JavaSet {
    const CLASS: &'static str = "java.util.Collections$UnmodifiableSet";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        for (name, function) in COLLECTION {
            class.function(name, NativeFunction::from_fn_ptr(*function));
        }
        for name in [
            "add",
            "addAll",
            "remove",
            "removeAll",
            "removeIf",
            "retainAll",
            "clear",
        ] {
            class.function(
                name,
                NativeFunction::from_fn_ptr(|this, values, context| {
                    let set = this.as_object();
                    let set = set.as_ref().and_then(|set| set.downcast_ref::<Self>());
                    if set.is_some_and(|set| set.fixed) {
                        REJECTED(this, values, context)
                    } else {
                        DETACHED(this, values, context)
                    }
                }),
            );
        }
        class.function(
            "toString",
            NativeFunction::from_fn_ptr(|this, _, context| {
                let items = this_elements(this, context)?;
                joined(&items, context)?.into_script(context)
            }),
        );
        class.function("hashCode", NativeFunction::from_fn_ptr(SET_HASH));
        class
            .property("length", |set, _| Ok((set.items.len() as i32).into()))
            .property("empty", |set, _| Ok(set.items.is_empty().into()));
    }
    fn same(&self, other: &Self) -> bool {
        self.items.len() == other.items.len()
            && self.items.iter().all(|item| contains(&other.items, item))
    }
    fn elements(object: &JsObject, _context: &mut Context) -> JsResult<Option<Vec<JsValue>>> {
        Ok(object.downcast_ref::<Self>().map(|set| set.items.clone()))
    }
}

/// An Iterable that isn't a Collection.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct JavaIterable {
    items: Vec<JsValue>,
}
impl JavaIterable {
    pub(crate) fn new(items: Vec<JsValue>) -> New<Self> {
        New(Self { items })
    }
}
impl JavaClass for JavaIterable {
    const CLASS: &'static str = "java.lang.Iterable";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        for (name, function) in COLLECTION {
            if matches!(*name, "iterator" | "forEach") {
                class.function(name, NativeFunction::from_fn_ptr(*function));
            }
        }
    }
    fn elements(object: &JsObject, _context: &mut Context) -> JsResult<Option<Vec<JsValue>>> {
        Ok(object.downcast_ref::<Self>().map(|i| i.items.clone()))
    }
}

/// java.util.Iterator over a snapshot.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct JavaIterator {
    items: Vec<JsValue>,
    #[unsafe_ignore_trace]
    next: Cell<usize>,
}
impl JavaIterator {
    pub(crate) fn new(items: Vec<JsValue>) -> Self {
        Self {
            items,
            next: Cell::new(0),
        }
    }
}
impl JavaClass for JavaIterator {
    const CLASS: &'static str = "java.util.Iterator";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("hasNext", |i, ()| i.next.get() < i.items.len())
            .method("next", |i, ()| {
                let index = i.next.get();
                let item = i.items.get(index).cloned().ok_or_else(|| {
                    Exception::without_message("java.util.NoSuchElementException")
                })?;
                i.next.set(index + 1);
                Ok::<_, Exception>(item)
            })
            .scoped("forEachRemaining", |i, (action,): (JsValue,), context| {
                let action = callback(&action)?;
                while let Some(item) = i.items.get(i.next.get()).cloned() {
                    i.next.set(i.next.get() + 1);
                    action.call(&JsValue::undefined(), &[item], context)?;
                }
                Ok(JsValue::null())
            });
        class.function("remove", NativeFunction::from_fn_ptr(DETACHED));
    }
}

/// java.util.Map.Entry.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct JavaEntry {
    key: JsValue,
    value: JsValue,
}
impl JavaEntry {
    pub(crate) fn new(key: JsValue, value: JsValue) -> New<Self> {
        New(Self { key, value })
    }
}
impl JavaClass for JavaEntry {
    const CLASS: &'static str = "java.util.Map$Entry";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("getKey", |e, ()| e.key.clone())
            .method("getValue", |e, ()| e.value.clone());
        class.function("setValue", NativeFunction::from_fn_ptr(REJECTED));
        class.function(
            "toString",
            NativeFunction::from_copy_closure(|this, _, context| {
                let Some((key, value)) = this.as_object().and_then(|object| {
                    object
                        .downcast_ref::<Self>()
                        .map(|e| (e.key.clone(), e.value.clone()))
                }) else {
                    return Err(Exception::cast(this, Self::CLASS).throw(context));
                };
                let key = key.to_string(context)?;
                let value = value.to_string(context)?;
                Ok(js_string!(&key, &js_string!("="), &value).into())
            }),
        );
        class.scoped("hashCode", |e, (): (), context| {
            Ok((java_hash(&e.key, context)? ^ java_hash(&e.value, context)?).into())
        });
    }
    fn same(&self, other: &Self) -> bool {
        java_equals(&self.key, &other.key) && java_equals(&self.value, &other.value)
    }
}

// ----------------------------------------------------------------- java.util.Map

/// The entries of a read-only Map with string keys.
pub(crate) trait Entries {
    /// Keys in the iteration order of the Java class.
    fn keys(&self) -> Vec<String>;
    fn count(&self) -> usize {
        self.keys().len()
    }
    /// Whether the class in Java rejects changes.
    fn fixed(&self) -> bool {
        true
    }
    /// None for an absent key. A present key can still have the value null.
    fn value(&self, key: &str, context: &mut Context) -> JsResult<Option<JsValue>>;
}

/// A Java Map. The script holds a proxy, because entries are also properties.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct JavaMap {
    #[unsafe_ignore_trace]
    entries: Rc<dyn Entries>,
}

/// The handler shared by the proxies of all maps, and the key under which a
/// proxy reveals the map behind it.
struct MapAccess {
    constructor: JsObject,
    handler: JsObject,
    target: JsSymbol,
}

/// Find what the Map objects need, before a script can change it.
pub(super) fn prepare_maps(context: &mut Context) -> JsResult<()> {
    map_access(context).map(drop)
}

fn map_access(context: &mut Context) -> JsResult<(JsObject, JsObject, JsSymbol)> {
    if let Some(access) = context.get_data::<MapAccess>() {
        return Ok((
            access.constructor.clone(),
            access.handler.clone(),
            access.target.clone(),
        ));
    }
    let constructor = context
        .global_object()
        .get(js_string!("Proxy"), context)?
        .as_object()
        .ok_or_else(|| type_error("Proxy is not available"))?;
    let handler = JsObject::with_null_proto();
    define(&handler, "get", MAP_GET, context);
    define(&handler, "has", MAP_HAS, context);
    define(&handler, "set", MAP_CHANGE, context);
    define(
        &handler,
        "deleteProperty",
        |_, _, _| Ok(true.into()),
        context,
    );
    let target =
        JsSymbol::new(Some(js_string!("map"))).ok_or_else(|| type_error("Too many symbols"))?;
    context.insert_data(MapAccess {
        constructor: constructor.clone(),
        handler: handler.clone(),
        target: target.clone(),
    });
    Ok((constructor, handler, target))
}

/// Create the script's view of a Java Map.
pub(crate) fn map(entries: Rc<dyn Entries>, context: &mut Context) -> JsResult<JsValue> {
    let map = instance(JavaMap { entries }, context);
    let (constructor, handler, _) = map_access(context)?;
    constructor
        .construct(&[map.into(), handler.into()], None, context)
        .map(JsValue::from)
}

fn entry_name(key: &JsValue) -> Option<String> {
    key.as_string().map(|key| key.to_std_string_lossy())
}

/// A method of java.util.Map comes before an entry with the same name.
const MAP_GET: Raw = |_, values, context| {
    let (target, key) = (argument(values, 0), argument(values, 1));
    let Some(object) = target.as_object() else {
        return Ok(JsValue::undefined());
    };
    if let Some(symbol) = key.as_symbol() {
        let hidden = map_access(context)?.2;
        return if symbol == hidden {
            Ok(target)
        } else {
            object.get(symbol, context)
        };
    }
    let property: PropertyKey = key.to_property_key(context)?;
    if object.has_property(property.clone(), context)? {
        return object.get(property, context);
    }
    let entries = object
        .downcast_ref::<JavaMap>()
        .map(|map| Rc::clone(&map.entries));
    match (entries, entry_name(&key)) {
        (Some(entries), Some(name)) => Ok(entries.value(&name, context)?.unwrap_or_default()),
        _ => Ok(JsValue::undefined()),
    }
};
const MAP_HAS: Raw = |_, values, context| {
    let (target, key) = (argument(values, 0), argument(values, 1));
    let Some(object) = target.as_object() else {
        return Ok(false.into());
    };
    let property: PropertyKey = key.to_property_key(context)?;
    if object.has_property(property, context)? {
        return Ok(true.into());
    }
    let entries = object
        .downcast_ref::<JavaMap>()
        .map(|map| Rc::clone(&map.entries));
    match (entries, entry_name(&key)) {
        (Some(entries), Some(name)) => Ok(entries.value(&name, context)?.is_some().into()),
        _ => Ok(false.into()),
    }
};

/// Every method that changes a Map. The first argument of a trap is the map.
const MAP_CHANGE: Raw = |this, values, context| {
    let known = match map_entries(this, context)? {
        Some(entries) => Some(entries),
        None => map_entries(&argument(values, 0), context)?,
    };
    if known.is_some_and(|entries| entries.fixed()) {
        REJECTED(this, values, context)
    } else {
        DETACHED(this, values, context)
    }
};

/// The map behind a proxy.
pub(crate) fn map_entries(
    value: &JsValue,
    context: &mut Context,
) -> JsResult<Option<Rc<dyn Entries>>> {
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    let entries = |object: &JsObject| {
        object
            .downcast_ref::<JavaMap>()
            .map(|map| Rc::clone(&map.entries))
    };
    if let Some(known) = entries(&object) {
        return Ok(Some(known));
    }
    if object.is_ordinary() || !context.has_data::<MapAccess>() {
        return Ok(None);
    }
    let hidden = map_access(context)?.2;
    Ok(object
        .get(hidden, context)?
        .as_object()
        .and_then(|target| entries(&target)))
}

fn this_map(this: &JsValue, context: &mut Context) -> JsResult<Rc<dyn Entries>> {
    match map_entries(this, context)? {
        Some(entries) => Ok(entries),
        None => Err(Exception::cast(this, "java.util.Map").throw(context)),
    }
}

/// Every key with its value.
fn pairs(entries: &dyn Entries, context: &mut Context) -> JsResult<Vec<(JsValue, JsValue)>> {
    entries
        .keys()
        .into_iter()
        .map(|key| {
            let value = entries.value(&key, context)?.unwrap_or_default();
            Ok((JsString::from(key).into(), value))
        })
        .collect()
}

const MAP: &[(&str, Raw)] = &[
    ("get", |this, values, context| {
        let entries = this_map(this, context)?;
        match entry_name(&argument(values, 0)) {
            Some(key) => entries.value(&key, context)?.into_script(context),
            None => Ok(JsValue::null()),
        }
    }),
    ("getOrDefault", |this, values, context| {
        let entries = this_map(this, context)?;
        let known = match entry_name(&argument(values, 0)) {
            Some(key) => entries.value(&key, context)?,
            None => None,
        };
        Ok(known.unwrap_or_else(|| argument(values, 1)))
    }),
    ("containsKey", |this, values, context| {
        let entries = this_map(this, context)?;
        match entry_name(&argument(values, 0)) {
            Some(key) => Ok(entries.value(&key, context)?.is_some().into()),
            None => Ok(false.into()),
        }
    }),
    ("containsValue", |this, values, context| {
        let entries = this_map(this, context)?;
        let wanted = argument(values, 0);
        Ok(pairs(&*entries, context)?
            .iter()
            .any(|(_, value)| java_equals(&wanted, value))
            .into())
    }),
    ("size", |this, _, context| {
        Ok((this_map(this, context)?.count() as i32).into())
    }),
    ("isEmpty", |this, _, context| {
        Ok((this_map(this, context)?.count() == 0).into())
    }),
    ("keySet", |this, _, context| {
        let keys = this_map(this, context)?.keys();
        JavaSet::of(keys, context)
    }),
    ("values", |this, _, context| {
        let entries = this_map(this, context)?;
        let values = pairs(&*entries, context)?;
        JavaSet::of(values.into_iter().map(|(_, value)| value), context)
    }),
    ("entrySet", |this, _, context| {
        let entries = this_map(this, context)?;
        let pairs = pairs(&*entries, context)?;
        JavaSet::of(
            pairs
                .into_iter()
                .map(|(key, value)| JavaEntry::new(key, value)),
            context,
        )
    }),
    ("forEach", |this, values, context| {
        let entries = this_map(this, context)?;
        let action = callback(&argument(values, 0))?;
        for (key, value) in pairs(&*entries, context)? {
            action.call(&JsValue::undefined(), &[key, value], context)?;
        }
        Ok(JsValue::null())
    }),
    ("toString", |this, _, context| {
        let entries = this_map(this, context)?;
        let mut text = String::from("{");
        for (index, (key, value)) in pairs(&*entries, context)?.iter().enumerate() {
            if index > 0 {
                text.push_str(", ");
            }
            text.push_str(&key.to_string(context)?.to_std_string_lossy());
            text.push('=');
            text.push_str(&value.to_string(context)?.to_std_string_lossy());
        }
        text.push('}');
        text.into_script(context)
    }),
    ("hashCode", |this, _, context| {
        let entries = this_map(this, context)?;
        let mut hash = 0i32;
        for (key, value) in pairs(&*entries, context)? {
            hash = hash.wrapping_add(java_hash(&key, context)? ^ java_hash(&value, context)?);
        }
        Ok(hash.into())
    }),
    ("equals", |this, values, context| {
        let mine = this_map(this, context)?;
        let Some(other) = map_entries(&argument(values, 0), context)? else {
            return Ok(false.into());
        };
        let (mine, other) = (pairs(&*mine, context)?, pairs(&*other, context)?);
        Ok((mine.len() == other.len()
            && mine.iter().all(|(key, value)| {
                other
                    .iter()
                    .any(|(k, v)| java_equals(key, k) && java_equals(value, v))
            }))
        .into())
    }),
    ("length", |this, _, context| {
        Ok((this_map(this, context)?.count() as i32).into())
    }),
];

impl JavaClass for JavaMap {
    const CLASS: &'static str = "java.util.Collections$UnmodifiableMap";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        for (name, function) in MAP {
            let function = NativeFunction::from_fn_ptr(*function);
            match *name {
                "length" => class.raw_property("length", function),
                "isEmpty" => {
                    class.function(name, function.clone());
                    class.raw_property("empty", function);
                }
                _ => {
                    class.function(name, function);
                }
            }
        }
        for name in [
            "put",
            "putAll",
            "putIfAbsent",
            "remove",
            "replace",
            "clear",
            "merge",
            "compute",
            "computeIfAbsent",
            "computeIfPresent",
        ] {
            class.function(name, NativeFunction::from_fn_ptr(MAP_CHANGE));
        }
    }
}
