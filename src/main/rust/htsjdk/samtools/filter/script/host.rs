//! Java objects as a script sees them.
//!
//! Every Rust type that stands for a Java class has one prototype per script
//! context, created together with the first instance. Its functions read the
//! Rust value when the script calls them, so a field that the script never
//! asks for is never converted.

use super::source::Uses;
use boa_engine::{
    error::PanicError,
    js_string,
    object::{
        builtins::{
            JsArray, JsFloat32Array, JsFloat64Array, JsFunction, JsInt16Array, JsInt32Array,
            JsInt8Array, JsProxy, JsTypedArray,
        },
        FunctionObjectBuilder, NativeObject,
    },
    property::PropertyDescriptor,
    Context, JsData, JsError, JsNativeError, JsObject, JsResult, JsString, JsSymbol, JsValue,
    NativeFunction,
};
use boa_gc::{Finalize, GcRef, Trace};
use std::{error::Error, marker::PhantomData, rc::Rc};

/// A Rust value that a script can use as an instance of a Java class.
pub(crate) trait JavaClass: NativeObject + Sized {
    /// Binary name of the class.
    const CLASS: &'static str;

    /// Declare the public methods. The methods of java.lang.Object are added
    /// to every class.
    fn describe(class: &mut ClassBuilder<'_, Self>);

    /// Runs before every method, for a class that shares data with the script.
    fn before_call(&self, _method: &str, _context: &mut Context) -> JsResult<()> {
        Ok(())
    }

    /// Object.toString. None stands for the text that java.lang.Object gives.
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(None)
    }

    /// Object.equals for two distinct instances.
    fn same(&self, _other: &Self) -> bool {
        false
    }

    /// Object.hashCode. None stands for the identity hash.
    fn hash(&self) -> Option<i32> {
        None
    }

    /// Whether Nashorn reads elements by position, as in a java.util.List.
    const INDEXED: bool = false;

    /// The element at a position, for a class with INDEXED.
    fn element(_object: &JsObject, _index: u32, _context: &mut Context) -> JsResult<JsValue> {
        Ok(JsValue::undefined())
    }

    /// Whether the class implements htsjdk.samtools.util.Locatable.
    const LOCATABLE: bool = false;

    /// The elements of a class that is also an Iterable.
    fn elements(_object: &JsObject, _context: &mut Context) -> JsResult<Option<Vec<JsValue>>> {
        Ok(None)
    }
}

/// A function of a prototype that takes its arguments as they are.
pub(super) type Raw = fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>;

/// The argument at a position, or undefined.
pub(super) fn argument(values: &[JsValue], index: usize) -> JsValue {
    values.get(index).cloned().unwrap_or_default()
}

/// Add a function to an object, like a method of a built-in prototype.
pub(super) fn define(object: &JsObject, name: &str, function: Raw, context: &mut Context) {
    define_function(object, name, function, true, context);
}

/// Add a method of a Java class. The script can't replace it.
pub(super) fn define_method(object: &JsObject, name: &str, function: Raw, context: &mut Context) {
    define_function(object, name, function, false, context);
}

fn define_function(
    object: &JsObject,
    name: &str,
    function: Raw,
    writable: bool,
    context: &mut Context,
) {
    let function = NativeFunction::from_fn_ptr(function);
    let function = FunctionObjectBuilder::new(context.realm(), function)
        .name(JsString::from(name))
        .build();
    object.insert_property(
        JsString::from(name),
        PropertyDescriptor::builder()
            .value(function)
            .writable(writable)
            .enumerable(false)
            .configurable(true),
    );
}

/// Add a property that calls a function.
pub(super) fn define_getter(object: &JsObject, name: &str, getter: JsFunction) {
    define_accessor(object, name, Some(getter), None);
}

struct Known<K>(Vec<(K, JsObject)>);

/// The one object for a key in this context, such as an enum constant. The
/// type of the key separates the kinds of objects.
pub(crate) fn unique<K: PartialEq + 'static>(
    key: K,
    context: &mut Context,
    make: impl FnOnce(&mut Context) -> JsObject,
) -> JsObject {
    let known = context
        .get_data::<Known<K>>()
        .and_then(|known| known.0.iter().find(|(other, _)| *other == key));
    if let Some((_, object)) = known {
        return object.clone();
    }
    let object = make(context);
    let mut known = context
        .remove_data::<Known<K>>()
        .map_or_else(Vec::new, |known| known.0);
    known.push((key, object.clone()));
    context.insert_data(Known(known));
    object
}

/// What the runtime knows about a class.
#[derive(Clone, Copy)]
pub(crate) struct ClassInfo {
    pub(crate) name: &'static str,
    pub(crate) indexed: bool,
    pub(crate) locatable: bool,
    pub(crate) same: fn(&JsObject, &JsObject) -> bool,
    pub(crate) elements: fn(&JsObject, &mut Context) -> JsResult<Option<Vec<JsValue>>>,
}

/// The data of the prototype object of a class.
#[derive(Trace, Finalize, JsData)]
struct ClassData(#[unsafe_ignore_trace] ClassInfo);

impl ClassInfo {
    /// An object without methods that marks its heirs as instances.
    pub(crate) fn prototype(self) -> JsObject {
        JsObject::from_proto_and_data(None, ClassData(self))
    }
}

/// The class of a host object, or None for an object made by the script.
pub(crate) fn class_of(object: &JsObject) -> Option<ClassInfo> {
    let prototype = object.prototype()?;
    let class = prototype.downcast_ref::<ClassData>()?;
    Some(class.0)
}

/// Java's name for the type of a script value, as in a ClassCastException.
pub(crate) fn type_name(value: &JsValue) -> &'static str {
    if let Some(object) = value.as_object() {
        return class_of(&object).map_or("a script object", |class| class.name);
    }
    if value.is_string() {
        "java.lang.String"
    } else if value.is_boolean() {
        "java.lang.Boolean"
    } else if value.as_i32().is_some() {
        "java.lang.Integer"
    } else if value.is_number() {
        "java.lang.Double"
    } else {
        "null"
    }
}

/// Object.equals between two script values.
pub(crate) fn java_equals(a: &JsValue, b: &JsValue) -> bool {
    match (a.as_object(), b.as_object()) {
        (Some(a), Some(b)) => {
            JsObject::equals(&a, &b) || class_of(&a).is_some_and(|class| (class.same)(&a, &b))
        }
        (None, None) => {
            if a.is_null_or_undefined() || b.is_null_or_undefined() {
                a.is_null_or_undefined() && b.is_null_or_undefined()
            } else {
                a.strict_equals(b)
            }
        }
        _ => false,
    }
}

// ---------------------------------------------------------------- exceptions

/// A Java exception. A script can catch it and ask for its message.
#[derive(Clone, Trace, Finalize, JsData)]
pub(crate) struct Exception {
    #[unsafe_ignore_trace]
    class: &'static str,
    #[unsafe_ignore_trace]
    message: Option<String>,
    /// Recreates the typed error for the caller of the filter.
    #[unsafe_ignore_trace]
    cause: Option<Rc<dyn Fn() -> Box<dyn Error + Send + Sync>>>,
}

impl Exception {
    pub(crate) fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: Some(message.into()),
            cause: None,
        }
    }
    pub(crate) fn without_message(class: &'static str) -> Self {
        Self {
            class,
            message: None,
            cause: None,
        }
    }
    /// Keep the typed error, so that it reaches the caller of the filter.
    pub(crate) fn from_error(
        class: &'static str,
        message: Option<&str>,
        error: impl Error + Clone + Send + Sync + 'static,
    ) -> Self {
        Self {
            class,
            message: message.map(str::to_owned),
            cause: Some(Rc::new(move || Box::new(error.clone()))),
        }
    }
    pub(crate) fn argument(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalArgumentException", message)
    }
    pub(crate) fn bounds(index: i32, length: usize) -> Self {
        Self::new(
            "java.lang.IndexOutOfBoundsException",
            format!("Index {index} out of bounds for length {length}"),
        )
    }
    pub(crate) fn cast(value: &JsValue, class: &str) -> Self {
        Self::new(
            "java.lang.ClassCastException",
            format!("Cannot cast {} to {class}", type_name(value)),
        )
    }
    pub(crate) fn class(&self) -> &'static str {
        self.class
    }
    pub(crate) fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }
    pub(crate) fn cause(&self) -> Option<Box<dyn Error + Send + Sync>> {
        self.cause.as_ref().map(|make| make())
    }
    /// Throwable.toString.
    pub(crate) fn describe_error(&self) -> String {
        match &self.message {
            Some(message) => format!("{}: {message}", self.class),
            None => self.class.to_owned(),
        }
    }
    pub(crate) fn throw(self, context: &mut Context) -> JsError {
        JsError::from_opaque(instance(self, context).into())
    }
}

impl JavaClass for Exception {
    const CLASS: &'static str = "java.lang.Throwable";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("getMessage", |e, ()| e.message.clone())
            .method("getLocalizedMessage", |e, ()| e.message.clone())
            .method("getCause", |_, ()| ())
            .getter("getClass", |e, context| {
                Ok(java_type(e.class, context).into())
            });
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.describe_error()))
    }
}

/// End the script. It can't catch this error, so that a gap in the binding
/// never takes the place of an exception that the script expects.
pub(crate) fn stop(message: impl Into<String>) -> JsError {
    PanicError::new(message.into()).into()
}

/// End the script, because it needs something that this binding lacks.
pub(crate) fn stop_unavailable(what: &str) -> JsError {
    stop(super::source::unavailable(what))
}

/// An error of the script itself, such as a call with the wrong arguments.
pub(crate) fn type_error(message: impl Into<String>) -> JsError {
    JsNativeError::typ().with_message(message.into()).into()
}

/// A call with a number of arguments that no form of the method has.
pub(super) fn no_such_method(class: &str, name: &str) -> JsError {
    type_error(format!(
        "Can not invoke method {class}.{name} with the passed arguments; they do not match any of its method signatures."
    ))
}

// ------------------------------------------------------ values for the script

/// Convert a result to the value that Java's method returns to a script.
pub(crate) trait IntoScript {
    fn into_script(self, context: &mut Context) -> JsResult<JsValue>;
}

macro_rules! direct {
    ($($type:ty),+) => {$(
        impl IntoScript for $type {
            fn into_script(self, _context: &mut Context) -> JsResult<JsValue> {
                Ok(JsValue::from(self))
            }
        }
    )+};
}
direct!(bool, i32, f64, JsString, JsObject);

impl IntoScript for JsValue {
    fn into_script(self, _context: &mut Context) -> JsResult<JsValue> {
        Ok(self)
    }
}
/// A void method, or a method that always returns null.
impl IntoScript for () {
    fn into_script(self, _context: &mut Context) -> JsResult<JsValue> {
        Ok(JsValue::null())
    }
}
/// java.lang.Long. Exact up to 2^53, as every number of a script.
impl IntoScript for i64 {
    fn into_script(self, _context: &mut Context) -> JsResult<JsValue> {
        Ok(i32::try_from(self).map_or_else(|_| JsValue::from(self as f64), JsValue::from))
    }
}
impl IntoScript for f32 {
    fn into_script(self, _context: &mut Context) -> JsResult<JsValue> {
        Ok(JsValue::from(f64::from(self)))
    }
}
impl IntoScript for &str {
    fn into_script(self, _context: &mut Context) -> JsResult<JsValue> {
        Ok(JsString::from(self).into())
    }
}
impl IntoScript for String {
    fn into_script(self, _context: &mut Context) -> JsResult<JsValue> {
        Ok(JsString::from(self).into())
    }
}
impl<T: IntoScript> IntoScript for Option<T> {
    fn into_script(self, context: &mut Context) -> JsResult<JsValue> {
        self.map_or(Ok(JsValue::null()), |value| value.into_script(context))
    }
}
impl<T: IntoScript, E: Into<Exception>> IntoScript for Result<T, E> {
    fn into_script(self, context: &mut Context) -> JsResult<JsValue> {
        match self {
            Ok(value) => value.into_script(context),
            Err(error) => Err(error.into().throw(context)),
        }
    }
}

/// java.lang.Character. A script sees an object that equals its text only
/// with the == operator.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct Character(#[unsafe_ignore_trace] pub(crate) u16);

impl IntoScript for Character {
    fn into_script(self, context: &mut Context) -> JsResult<JsValue> {
        let object = unique(self.0, context, |context| instance(self, context));
        Ok(object.into())
    }
}
impl JavaClass for Character {
    const CLASS: &'static str = "java.lang.Character";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .on_object("charValue", |object, (), _| Ok(object.clone().into()))
            .method("compareTo", |c, (other,): (Instance<Self>,)| {
                let other = other.required()?.0;
                Ok::<_, Exception>(i32::from(c.0) - i32::from(other))
            });
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(String::from_utf16_lossy(&[self.0])))
    }
    fn same(&self, other: &Self) -> bool {
        self.0 == other.0
    }
    fn hash(&self) -> Option<i32> {
        Some(i32::from(self.0))
    }
}

/// A new instance of a Java class.
pub(crate) struct New<T>(pub(crate) T);
impl<T: JavaClass> IntoScript for New<T> {
    fn into_script(self, context: &mut Context) -> JsResult<JsValue> {
        Ok(instance(self.0, context).into())
    }
}

/// byte[] with Java's signed elements.
pub(crate) struct Bytes<'a>(pub(crate) &'a [u8]);
impl IntoScript for Bytes<'_> {
    fn into_script(self, context: &mut Context) -> JsResult<JsValue> {
        let items = self.0.iter().map(|byte| i32::from(*byte as i8).into());
        Ok(java_array("[B", items, context)?.into())
    }
}

macro_rules! array {
    ($($type:ty => $name:literal $wide:ty),+) => {$(
        impl IntoScript for Vec<$type> {
            fn into_script(self, context: &mut Context) -> JsResult<JsValue> {
                let items = self.into_iter().map(|item| <$wide>::from(item).into());
                Ok(java_array($name, items, context)?.into())
            }
        }
    )+};
}
array!(i16 => "[S" i32, i32 => "[I" i32, f32 => "[F" f64, f64 => "[D" f64);

#[derive(PartialEq)]
struct ArrayClass(&'static str);

/// What the script can do. The filter sets this before it runs the script.
pub(crate) fn uses(context: &Context) -> Uses {
    context.get_data::<Uses>().copied().unwrap_or_default()
}

/// A Java array. The engine reads the elements and the length of
/// a script array much faster than those of a typed array, so this is one,
/// with a prototype that tells its class. A script that can assign to an
/// element gets a typed array for numbers, which converts the value as Java does and has
/// a fixed length.
pub(crate) fn java_array(
    name: &'static str,
    items: impl Iterator<Item = JsValue>,
    context: &mut Context,
) -> JsResult<JsObject> {
    let numbers = matches!(name, "[B" | "[S" | "[I" | "[F" | "[D");
    let array: JsObject = if uses(context).element_changes && numbers {
        let integers = |items: Vec<JsValue>| items.into_iter().map(|item| item.as_i32());
        let items: Vec<_> = items.collect();
        match name {
            "[B" => JsInt8Array::from_iter(
                integers(items).map(|item| item.unwrap_or_default() as i8),
                context,
            )?
            .into(),
            "[S" => JsInt16Array::from_iter(
                integers(items).map(|item| item.unwrap_or_default() as i16),
                context,
            )?
            .into(),
            "[I" => {
                JsInt32Array::from_iter(integers(items).map(Option::unwrap_or_default), context)?
                    .into()
            }
            "[F" => JsFloat32Array::from_iter(
                items
                    .iter()
                    .map(|item| item.as_number().unwrap_or_default() as f32),
                context,
            )?
            .into(),
            _ => JsFloat64Array::from_iter(
                items
                    .iter()
                    .map(|item| item.as_number().unwrap_or_default()),
                context,
            )?
            .into(),
        }
    } else {
        JsArray::from_iter(items, context).into()
    };
    let prototype = unique(ArrayClass(name), context, |context| {
        super::collections::array_prototype(name, context)
    });
    array.set_prototype(Some(prototype));
    super::collections::fix_size(&array, context);
    Ok(array)
}

/// The length of an array of either kind.
pub(super) fn array_length(object: &JsObject, context: &mut Context) -> JsResult<usize> {
    if object.is_array() {
        let length = object.get(js_string!("length"), context)?;
        return Ok(length.to_length(context)? as usize);
    }
    JsTypedArray::from_object(object.clone())?.length(context)
}

/// Whether an object is an array of the script or of Java, or a List.
pub(crate) fn is_array(object: &JsObject) -> bool {
    object.is_array() || JsTypedArray::from_object(object.clone()).is_ok()
}

// ---------------------------------------------------------- data of the record

/// An array or a List that belongs to the record or to the header. In HTSJDK
/// the script would change the record with it. The filter compares it after
/// the script has run.
struct Lent {
    object: JsObject,
    items: Vec<JsValue>,
    method: &'static str,
}
#[derive(Default)]
struct AllLent(Vec<Lent>);

/// Give the script an array or a List whose elements it must not change.
/// `method` is what the script has called.
pub(crate) fn lend(
    object: JsObject,
    method: &'static str,
    context: &mut Context,
) -> JsResult<JsValue> {
    if uses(context).element_changes {
        let mut lent = context.remove_data::<AllLent>().unwrap_or_default();
        // A script often asks for the same object several times.
        let known = lent.0.iter().rev().take(8);
        if !known
            .into_iter()
            .any(|known| JsObject::equals(&known.object, &object))
        {
            let items = super::collections::indexed_elements(&object, context)?;
            lent.0.push(Lent {
                object: object.clone(),
                items,
                method,
            });
        }
        context.insert_data(*lent);
    }
    Ok(object.into())
}

/// Lend what a method returns, if it is an array or a List.
pub(crate) fn lend_value(
    value: JsValue,
    method: &'static str,
    context: &mut Context,
) -> JsResult<JsValue> {
    match value.as_object() {
        Some(object) if class_of(&object).is_some() && is_array(&object) => {
            lend(object, method, context)
        }
        _ => Ok(value),
    }
}

/// Stop if the script has changed something that was lent to it.
pub(crate) fn take_back(context: &mut Context) -> JsResult<()> {
    if !context.has_data::<AllLent>() {
        return Ok(());
    }
    let lent = context.remove_data::<AllLent>().unwrap_or_default();
    for Lent {
        object,
        items,
        method,
    } in lent.0
    {
        let now = super::collections::indexed_elements(&object, context)?;
        if now.len() != items.len() || !now.iter().zip(&items).all(|(a, b)| a.strict_equals(b)) {
            return Err(stop_unavailable(&format!(
                "Changing an element of {method}"
            )));
        }
    }
    Ok(())
}

// ----------------------------------------------------- arguments of a method

/// One argument, converted like Nashorn converts it to the declared type.
pub(crate) trait Argument: Sized {
    /// Whether an overload exists without this argument.
    const OPTIONAL: bool = false;
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self>;
    fn absent() -> Option<Self> {
        None
    }
}

impl Argument for JsValue {
    fn read(value: &JsValue, _context: &mut Context) -> JsResult<Self> {
        Ok(value.clone())
    }
}
impl Argument for i32 {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        match value.as_i32() {
            Some(number) => Ok(number),
            None => value.to_i32(context),
        }
    }
}
impl Argument for i64 {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        Ok(value.to_number(context)? as i64)
    }
}
impl Argument for f64 {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        value.to_number(context)
    }
}
impl Argument for bool {
    fn read(value: &JsValue, _context: &mut Context) -> JsResult<Self> {
        Ok(value.to_boolean())
    }
}

/// java.lang.String, which can be null.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Text(pub(crate) Option<String>);
impl Text {
    pub(crate) fn as_deref(&self) -> Option<&str> {
        self.0.as_deref()
    }
}
impl Argument for Text {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        if let Some(text) = value.as_string() {
            return Ok(Self(Some(text.to_std_string_lossy())));
        }
        if value.is_null() {
            return Ok(Self(None));
        }
        if let Some(object) = value.as_object() {
            if let Some(character) = object.downcast_ref::<Character>() {
                return Ok(Self(Some(String::from_utf16_lossy(&[character.0]))));
            }
            if class_of(&object).is_some() {
                return Err(Exception::cast(value, "java.lang.String").throw(context));
            }
        }
        Ok(Self(Some(value.to_string(context)?.to_std_string_lossy())))
    }
}

/// An instance of a given Java class, or null.
pub(crate) struct Instance<T: JavaClass>(Option<JsObject<T>>);
impl<T: JavaClass> Instance<T> {
    pub(crate) fn get(&self) -> Option<GcRef<'_, T>> {
        self.0
            .as_ref()
            .map(|object| GcRef::map(object.borrow(), |object| object.data()))
    }
    /// The instance where Java would fail with a NullPointerException.
    pub(crate) fn required(&self) -> Result<GcRef<'_, T>, Exception> {
        self.get()
            .ok_or_else(|| Exception::without_message("java.lang.NullPointerException"))
    }
}
impl<T: JavaClass> Argument for Instance<T> {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        if value.is_null_or_undefined() {
            return Ok(Self(None));
        }
        match value.as_object().map(JsObject::downcast::<T>) {
            Some(Ok(object)) => Ok(Self(Some(object))),
            _ => Err(Exception::cast(value, T::CLASS).throw(context)),
        }
    }
}

/// An argument that one of the overloads omits.
pub(crate) struct Omittable<T>(pub(crate) Option<T>);
impl<T: Argument> Argument for Omittable<T> {
    const OPTIONAL: bool = true;
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        T::read(value, context).map(|value| Self(Some(value)))
    }
    fn absent() -> Option<Self> {
        Some(Self(None))
    }
}

/// The parameter list of a method.
pub(crate) trait Arguments: Sized {
    const LEAST: usize;
    const MOST: usize;
    fn read_all(values: &[JsValue], context: &mut Context) -> JsResult<Self>;
}
impl Arguments for () {
    const LEAST: usize = 0;
    const MOST: usize = 0;
    fn read_all(_values: &[JsValue], _context: &mut Context) -> JsResult<Self> {
        Ok(())
    }
}
macro_rules! arguments {
    ($($name:ident $index:tt),+) => {
        impl<$($name: Argument),+> Arguments for ($($name,)+) {
            const LEAST: usize = 0 $(+ !$name::OPTIONAL as usize)+;
            const MOST: usize = [$($index),+].len();
            fn read_all(values: &[JsValue], context: &mut Context) -> JsResult<Self> {
                Ok(($(
                    match (values.get($index), $name::absent()) {
                        (Some(value), _) => $name::read(value, context)?,
                        (None, Some(absent)) => absent,
                        (None, None) => return Err(type_error("Missing argument")),
                    },
                )+))
            }
        }
    };
}
arguments!(A 0);
arguments!(A 0, B 1);
arguments!(A 0, B 1, C 2);
arguments!(A 0, B 1, C 2, D 3);

// ------------------------------------------------------------ class prototypes

struct Prototype<T> {
    object: JsObject,
    class: PhantomData<T>,
}

fn prototype<T: JavaClass>(context: &mut Context) -> JsObject {
    if let Some(known) = context.get_data::<Prototype<T>>() {
        return known.object.clone();
    }
    let mut class = ClassBuilder::<T>::new(context);
    class.object_methods();
    T::describe(&mut class);
    let object = class.finish();
    object.set_prototype(last_resort::<T>(context));
    context.insert_data(Prototype::<T> {
        object: object.clone(),
        class: PhantomData,
    });
    object
}

/// The end of the prototype chain. A property that neither the object nor its
/// class has arrives here together with the object. A class with positions
/// looks for an element. An assignment has no effect, as in Nashorn, where a
/// Java object can't get new properties.
fn last_resort<T: JavaClass>(context: &mut Context) -> Option<JsObject> {
    fn index(values: &[JsValue]) -> Option<u32> {
        let key = values.get(1)?.as_string()?.to_std_string().ok()?;
        let index: u32 = key.parse().ok()?;
        (index.to_string() == key).then_some(index)
    }
    let end = JsProxy::builder(JsObject::with_null_proto());
    let end = if T::INDEXED {
        end.get(|_, values, context| {
            match (index(values), values.get(2).and_then(JsValue::as_object)) {
                (Some(index), Some(object)) => T::element(&object, index, context),
                _ => Ok(JsValue::undefined()),
            }
        })
        // This trap doesn't learn the object. The array functions of
        // ECMAScript, which only ask below the length, get what they need.
        .has(|_, values, _| Ok(index(values).is_some().into()))
        .set(|_, values, context| {
            let object = values.get(3).and_then(JsValue::as_object);
            if let (Some(index), Some(object)) = (index(values), object) {
                if !T::element(&object, index, context)?.is_undefined() {
                    let class = "java.lang.UnsupportedOperationException";
                    return Err(Exception::without_message(class).throw(context));
                }
            }
            Ok(false.into())
        })
    } else {
        end.set(|_, _, _| Ok(false.into()))
    };
    end.build(context).ok().map(JsObject::from)
}

/// Create a host object. Instances of one class share their shape, which lets
/// the engine cache the property lookups of a script.
pub(crate) fn instance<T: JavaClass>(value: T, context: &mut Context) -> JsObject {
    let prototype = prototype::<T>(context);
    JsObject::new(context.root_shape(), prototype, value).upcast()
}

/// The JavaBean property that a getter or setter defines. A name that starts
/// with two capitals, as in getSNP or getMDTag, keeps its case.
pub(crate) fn property_name(method: &str, prefix: &str) -> Option<String> {
    let mut property = method.strip_prefix(prefix)?.to_owned();
    let bytes = property.as_bytes();
    if !bytes.first()?.is_ascii_uppercase() {
        return None;
    }
    if !bytes.get(1).is_some_and(u8::is_ascii_uppercase) {
        property[..1].make_ascii_lowercase();
    }
    Some(property)
}

/// Collects the methods of one class on its prototype.
pub(crate) struct ClassBuilder<'c, T> {
    object: JsObject,
    pub(crate) context: &'c mut Context,
    getters: Vec<(String, JsFunction)>,
    setters: Vec<(String, JsFunction)>,
    class: PhantomData<T>,
}

fn receiver<T: JavaClass>(this: &JsValue, context: &mut Context) -> JsResult<JsObject> {
    match this.as_object() {
        Some(object) if object.is::<T>() => Ok(object),
        _ => Err(Exception::cast(this, T::CLASS).throw(context)),
    }
}
fn check_count<A: Arguments>(class: &str, name: &str, count: usize) -> JsResult<()> {
    if (A::LEAST..=A::MOST).contains(&count) {
        return Ok(());
    }
    Err(no_such_method(class, name))
}

impl<'c, T: JavaClass> ClassBuilder<'c, T> {
    fn new(context: &'c mut Context) -> Self {
        let info = ClassInfo {
            name: T::CLASS,
            indexed: T::INDEXED,
            locatable: T::LOCATABLE,
            same: |a, b| match (a.downcast_ref::<T>(), b.downcast_ref::<T>()) {
                (Some(a), Some(b)) => a.same(&b),
                _ => false,
            },
            elements: T::elements,
        };
        Self {
            object: info.prototype(),
            context,
            getters: Vec::new(),
            setters: Vec::new(),
            class: PhantomData,
        }
    }

    /// Install a function that receives the raw arguments.
    pub(crate) fn function(&mut self, name: &'static str, function: NativeFunction) -> JsFunction {
        self.named_function(name, name, function)
    }
    fn named_function(
        &mut self,
        name: &'static str,
        shown: &'static str,
        function: NativeFunction,
    ) -> JsFunction {
        let function = FunctionObjectBuilder::new(self.context.realm(), function)
            .name(js_string!(shown))
            .build();
        // Nashorn ignores an assignment to a method.
        self.object.insert_property(
            js_string!(name),
            PropertyDescriptor::builder()
                .value(function.clone())
                .writable(false)
                .enumerable(false)
                .configurable(true),
        );
        function
    }

    fn declare(&mut self, name: &'static str, least: usize, most: usize, function: NativeFunction) {
        if name == "length" {
            self.function(super::source::LENGTH, function.clone());
        }
        let function = self.function(name, function);
        if least == 0 {
            for prefix in ["get", "is"] {
                if let Some(property) = property_name(name, prefix) {
                    self.getters.push((property, function.clone()));
                }
            }
        }
        if (least..=most).contains(&1) {
            if let Some(property) = property_name(name, "set") {
                self.setters.push((property, function));
            }
        }
    }

    /// A method that needs only the Rust value and its arguments.
    pub(crate) fn method<A, R, F>(&mut self, name: &'static str, body: F) -> &mut Self
    where
        A: Arguments + 'static,
        R: IntoScript,
        F: Fn(&T, A) -> R + Copy + 'static,
    {
        let function = NativeFunction::from_copy_closure(move |this, values, context| {
            let object = receiver::<T>(this, context)?;
            check_count::<A>(T::CLASS, name, values.len())?;
            let arguments = A::read_all(values, context)?;
            let result = {
                let host = object
                    .downcast_ref::<T>()
                    .ok_or_else(|| type_error("Unexpected receiver"))?;
                host.before_call(name, context)?;
                body(&host, arguments)
            };
            result.into_script(context)
        });
        self.declare(name, A::LEAST, A::MOST, function);
        self
    }

    /// A getter whose result borrows from the Rust value.
    pub(crate) fn getter<F>(&mut self, name: &'static str, body: F) -> &mut Self
    where
        F: Fn(&T, &mut Context) -> JsResult<JsValue> + Copy + 'static,
    {
        self.scoped(name, move |host, (), context| body(host, context))
    }

    /// A method that also needs the script context, for example to create
    /// other host objects or to call a function of the script.
    pub(crate) fn scoped<A, F>(&mut self, name: &'static str, body: F) -> &mut Self
    where
        A: Arguments + 'static,
        F: Fn(&T, A, &mut Context) -> JsResult<JsValue> + Copy + 'static,
    {
        let function = NativeFunction::from_copy_closure(move |this, values, context| {
            let object = receiver::<T>(this, context)?;
            check_count::<A>(T::CLASS, name, values.len())?;
            let arguments = A::read_all(values, context)?;
            let host = object
                .downcast_ref::<T>()
                .ok_or_else(|| type_error("Unexpected receiver"))?;
            host.before_call(name, context)?;
            body(&host, arguments, context)
        });
        self.declare(name, A::LEAST, A::MOST, function);
        self
    }

    /// A method that works on the object itself.
    pub(crate) fn on_object<A, F>(&mut self, name: &'static str, body: F) -> &mut Self
    where
        A: Arguments + 'static,
        F: Fn(&JsObject, A, &mut Context) -> JsResult<JsValue> + Copy + 'static,
    {
        let function = NativeFunction::from_copy_closure(move |this, values, context| {
            let object = receiver::<T>(this, context)?;
            check_count::<A>(T::CLASS, name, values.len())?;
            let arguments = A::read_all(values, context)?;
            body(&object, arguments, context)
        });
        self.declare(name, A::LEAST, A::MOST, function);
        self
    }

    /// A property without a getter method, such as a public field.
    pub(crate) fn property<F>(&mut self, name: &'static str, body: F) -> &mut Self
    where
        F: Fn(&T, &mut Context) -> JsResult<JsValue> + Copy + 'static,
    {
        self.raw_property(
            name,
            NativeFunction::from_copy_closure(move |this, _, context| {
                let object = receiver::<T>(this, context)?;
                let host = object
                    .downcast_ref::<T>()
                    .ok_or_else(|| type_error("Unexpected receiver"))?;
                body(&host, context)
            }),
        );
        self
    }
    pub(crate) fn raw_property(&mut self, name: &'static str, getter: NativeFunction) {
        let getter = getter.to_js_function(self.context.realm());
        self.getters.push((name.to_owned(), getter));
    }

    /// Public methods of the Java class that a script can't call here. The
    /// properties that they define in Nashorn stop the script as well.
    pub(crate) fn unsupported(&mut self, names: &'static [&'static str]) -> &mut Self {
        for name in names {
            let function = NativeFunction::from_copy_closure(move |_, _, _| {
                Err(stop_unavailable(&format!("{}.{name}", T::CLASS)))
            });
            let function = self.named_function(name, "unavailable", function);
            for prefix in ["get", "is"] {
                if let Some(property) = property_name(name, prefix) {
                    self.getters.push((property, function.clone()));
                }
            }
            if let Some(property) = property_name(name, "set") {
                self.setters.push((property, function));
            }
        }
        self
    }

    fn object_methods(&mut self) {
        self.function(
            "toString",
            NativeFunction::from_copy_closure(|this, _, context| {
                let object = receiver::<T>(this, context)?;
                let text = match object.downcast_ref::<T>() {
                    Some(host) => {
                        host.before_call("toString", context)?;
                        Some(host.text())
                    }
                    None => None,
                };
                match text {
                    Some(Ok(Some(text))) => text.into_script(context),
                    Some(Err(error)) => Err(error.throw(context)),
                    _ => format!("{}@{:x}", T::CLASS, identity(&object)).into_script(context),
                }
            }),
        );
        self.function(
            "equals",
            NativeFunction::from_copy_closure(|this, values, _| {
                let other = values.first().cloned().unwrap_or_default();
                Ok(java_equals(this, &other).into())
            }),
        );
        self.function(
            "hashCode",
            NativeFunction::from_copy_closure(|this, _, context| {
                let object = receiver::<T>(this, context)?;
                let hash = object.downcast_ref::<T>().and_then(|host| host.hash());
                Ok(hash.unwrap_or_else(|| identity(&object) as i32).into())
            }),
        );
        let class = self.function(
            "getClass",
            NativeFunction::from_copy_closure(|_, _, context| {
                Ok(java_type(T::CLASS, context).into())
            }),
        );
        self.getters.push(("class".to_owned(), class));
        self.unsupported(&["notify", "notifyAll", "wait"]);
        if T::INDEXED {
            // Array.prototype.concat adds the elements.
            super::collections::define_spread(&self.object, self.context);
        }
        not_a_script_object(&self.object, T::CLASS, self.context);
    }

    fn finish(self) -> JsObject {
        let Self {
            object,
            getters,
            mut setters,
            ..
        } = self;
        // A class can replace a method of java.lang.Object.
        for (property, getter) in getters.into_iter().rev() {
            let setter = setters
                .iter()
                .position(|(name, _)| *name == property)
                .map(|index| setters.swap_remove(index).1);
            define_accessor(&object, &property, Some(getter), setter);
        }
        for (property, setter) in setters {
            define_accessor(&object, &property, None, Some(setter));
        }
        object
    }
}

/// What the functions of ECMAScript make of a Java object: JSON leaves it out,
/// and Object.prototype.toString gives its class.
pub(super) fn not_a_script_object(object: &JsObject, class: &str, context: &mut Context) {
    define(
        object,
        "toJSON",
        |_, _, _| Ok(JsValue::undefined()),
        context,
    );
    object.insert_property(
        JsSymbol::to_string_tag(),
        PropertyDescriptor::builder()
            .value(JsString::from(class))
            .writable(false)
            .enumerable(false)
            .configurable(false),
    );
}

/// A method takes precedence over a property with the same name.
fn define_accessor(
    object: &JsObject,
    property: &str,
    getter: Option<JsFunction>,
    setter: Option<JsFunction>,
) {
    let key = JsString::from(property);
    if object
        .borrow()
        .properties()
        .contains_key(&key.clone().into())
    {
        return;
    }
    object.insert_property(
        key,
        PropertyDescriptor::builder()
            .maybe_get(getter)
            .maybe_set(setter)
            .enumerable(false)
            .configurable(true),
    );
}

pub(super) fn identity(object: &JsObject) -> u32 {
    // Only stable within a call chain that keeps the object alive, which is
    // all that Object.hashCode promises. It is never negative in Java.
    (std::ptr::from_ref(&*object.borrow()) as usize >> 4) as u32 & (u32::MAX >> 1)
}

// ------------------------------------------------------------ java.lang.Class

/// java.lang.Class, as far as a script can use it without reflection.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct JavaType {
    #[unsafe_ignore_trace]
    name: String,
}

impl JavaType {
    /// The usual name of the class of an array.
    fn array(&self) -> Option<&'static str> {
        Some(match self.name.as_str() {
            "[B" => "byte[]",
            "[S" => "short[]",
            "[I" => "int[]",
            "[F" => "float[]",
            "[D" => "double[]",
            _ => return None,
        })
    }
}

/// The one Class object of a name, so that == works as in Java.
pub(crate) fn java_type(name: &str, context: &mut Context) -> JsObject {
    unique(name.to_owned(), context, |context| {
        let name = name.to_owned();
        instance(JavaType { name }, context)
    })
}

const CLASS_MISSING: &[&str] = &[
    "asSubclass",
    "cast",
    "getAnnotations",
    "getClassLoader",
    "getComponentType",
    "getConstructor",
    "getConstructors",
    "getDeclaredConstructors",
    "getDeclaredField",
    "getDeclaredFields",
    "getDeclaredMethod",
    "getDeclaredMethods",
    "getEnclosingClass",
    "getEnumConstants",
    "getField",
    "getFields",
    "getInterfaces",
    "getMethod",
    "getMethods",
    "getModifiers",
    "getPackage",
    "getPackageName",
    "getResource",
    "getResourceAsStream",
    "getSuperclass",
    "isAnonymousClass",
    "isArray",
    "isAssignableFrom",
    "isEnum",
    "isInstance",
    "isInterface",
    "isPrimitive",
    "newInstance",
];

impl JavaClass for JavaType {
    const CLASS: &'static str = "java.lang.Class";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("getName", |t, ()| t.name.clone())
            .method("getTypeName", |t, ()| {
                t.array().unwrap_or(&t.name).to_owned()
            })
            .method("getSimpleName", |t, ()| {
                let name = t.name.rsplit(['.', '$']).next();
                t.array().or(name).map(str::to_owned)
            })
            .unsupported(CLASS_MISSING);
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(format!("class {}", self.name)))
    }
}
