//! The global objects of a script.
//!
//! The engine offers more than Nashorn. A script can test whether a function
//! exists, so what Nashorn doesn't have is removed. What Nashorn has and this
//! binding lacks stops the script when it is used.

use super::{
    choice,
    collections::{elements, map_entries, object_array},
    dates,
    host::{argument, class_of, define, stop, stop_unavailable, type_error, uses, IntoScript, Raw},
    loops,
    names::{ARRAY_FUNCTIONS, LAST_MATCH},
    primitives,
    source::{
        prepare_evaluated, Binding, Unfit, Uses, DATE, DIVISOR, EITHER, JAVA, RESULT, SOURCE,
        UNAVAILABLE_GLOBALS,
    },
};
use boa_engine::{
    js_string,
    object::{builtins::JsFunction, FunctionObjectBuilder},
    property::PropertyDescriptor,
    property::PropertyKey,
    Context, JsNativeError, JsObject, JsResult, JsString, JsSymbol, JsValue, NativeFunction,
};
use boa_gc::{Gc, GcRefCell};
use std::io::Write;

/// The properties of the objects of Nashorn. A name after `!` is a function
/// that this binding lacks.
const NASHORN: &[(&str, &str)] = &[
    (
        "",
        "Array ArrayBuffer Boolean DataView Date Error EvalError Float32Array Float64Array \
         Function Infinity Int16Array Int32Array Int8Array JSON Math NaN Number Object RangeError \
         ReferenceError RegExp String SyntaxError TypeError URIError Uint16Array Uint32Array \
         Uint8Array Uint8ClampedArray decodeURI decodeURIComponent encodeURI encodeURIComponent \
         escape eval isFinite isNaN parseFloat parseInt undefined unescape",
    ),
    (
        "Object",
        "create defineProperties defineProperty freeze getOwnPropertyDescriptor \
         getOwnPropertyNames getPrototypeOf isExtensible isFrozen isSealed keys length name \
         preventExtensions prototype seal setPrototypeOf !bindProperties \
         !setIndexedPropertiesToExternalArrayData",
    ),
    (
        "Object.prototype",
        "__proto__ constructor hasOwnProperty isPrototypeOf propertyIsEnumerable toLocaleString \
         toString valueOf",
    ),
    (
        "Function.prototype",
        "apply arguments bind call caller constructor length name toString !toSource",
    ),
    ("Array", "isArray length name prototype"),
    (
        "Array.prototype",
        "concat constructor every filter forEach indexOf join lastIndexOf length map pop push \
         reduce reduceRight reverse shift slice some sort splice toLocaleString toString unshift \
         !assertNumeric",
    ),
    ("String", "fromCharCode length name prototype"),
    // Some of these come from java.lang.String. localeCompare follows the
    // language of the user.
    (
        "String.prototype",
        "charAt charCodeAt codePointAt concat constructor endsWith indexOf lastIndexOf length \
         match repeat replace search slice split startsWith substr substring \
         toLocaleLowerCase toLocaleUpperCase toLowerCase toString toUpperCase trim trimLeft \
         trimRight valueOf !localeCompare",
    ),
    (
        "Number",
        "MAX_VALUE MIN_VALUE NEGATIVE_INFINITY NaN POSITIVE_INFINITY length name prototype",
    ),
    (
        "Number.prototype",
        "constructor toExponential toFixed toLocaleString toPrecision toString valueOf",
    ),
    ("Date", "UTC length name now parse prototype"),
    (
        "Date.prototype",
        "constructor getDate getDay getFullYear getHours getMilliseconds getMinutes getMonth \
         getSeconds getTime getTimezoneOffset getUTCDate getUTCDay getUTCFullYear getUTCHours \
         getUTCMilliseconds getUTCMinutes getUTCMonth getUTCSeconds getYear setDate setFullYear \
         setHours setMilliseconds setMinutes setMonth setSeconds setTime setUTCDate \
         setUTCFullYear setUTCHours setUTCMilliseconds setUTCMinutes setUTCMonth setUTCSeconds \
         setYear toDateString toGMTString toISOString toJSON toLocaleDateString toLocaleString \
         toLocaleTimeString toString toTimeString toUTCString valueOf",
    ),
    (
        "Math",
        "E LN10 LN2 LOG10E LOG2E PI SQRT1_2 SQRT2 abs acos asin atan atan2 ceil cos exp floor \
         log max min pow random round sin sqrt tan",
    ),
    ("JSON", "parse stringify"),
    (
        "Error",
        "length name prototype !captureStackTrace !dumpStack",
    ),
    (
        "Error.prototype",
        "constructor message name toString !columnNumber !fileName !getStackTrace !lineNumber \
         !nashornException !printStackTrace !stack",
    ),
];

/// Define what a script finds besides the header and the record.
pub(crate) fn install_globals(uses: Uses, context: &mut Context) -> JsResult<()> {
    context.insert_data(uses);
    primitives::install_legacy(context)?;
    dates::install(DATE, context)?;
    super::regexp::install_source(context)?;
    // The Map objects need what is removed below.
    super::collections::prepare_maps(context)?;
    loops::install(context)?;
    for (path, names) in NASHORN {
        restrict(path, names, context)?;
    }
    primitives::install(context)?;
    let global = context.global_object();
    for (name, _) in UNAVAILABLE_GLOBALS {
        guard(&global, name, name, context);
    }
    loops::install_globals(context);
    define(&global, "print", print, context);
    define(&global, SOURCE, evaluated_source, context);
    define(&global, EITHER, choice::either, context);
    let divisor: Raw = |_, values, _| Ok(choice::divisor(&argument(values, 0)));
    define(&global, DIVISOR, divisor, context);
    global.insert_property(js_string!(RESULT), hidden(JsValue::undefined()));
    let java = JsObject::with_object_proto(context.intrinsics());
    define(&java, "from", java_from, context);
    for name in JAVA {
        guard(&java, name, &format!("Java.{name}"), context);
    }
    global.insert_property(js_string!("Java"), hidden(java.into()));
    name_global(&global, context);
    object_functions(context)?;
    if uses.expressions {
        super::regexp::install(context)?;
    }
    if uses.last_match {
        remember_matches(context)?;
    }
    if uses.lends_array_functions {
        check_array_functions(context)?;
    }
    Ok(())
}

/// The text of the global object is `[object global]`, but not the one of an
/// object that inherits from it.
fn name_global(global: &JsObject, context: &mut Context) {
    let get = NativeFunction::from_copy_closure_with_captures(
        |this, _, global, _| {
            let own = this.as_object();
            let own = own.is_some_and(|this| JsObject::equals(&this, global));
            Ok(if own {
                js_string!("global").into()
            } else {
                JsValue::undefined()
            })
        },
        global.clone(),
    );
    global.insert_property(
        JsSymbol::to_string_tag(),
        PropertyDescriptor::builder()
            .get(get.to_js_function(context.realm()))
            .enumerable(false)
            .configurable(true),
    );
}

pub(super) fn hidden(value: JsValue) -> PropertyDescriptor {
    PropertyDescriptor::builder()
        .value(value)
        .writable(true)
        .enumerable(false)
        .configurable(true)
        .build()
}

/// The object at a path such as `Array.prototype`.
pub(super) fn at(path: &str, context: &mut Context) -> JsResult<JsObject> {
    let mut object = context.global_object();
    for name in path.split('.').filter(|name| !name.is_empty()) {
        object = object
            .get(JsString::from(name), context)?
            .as_object()
            .ok_or_else(|| type_error(format!("Missing built-in object {path}")))?;
    }
    Ok(object)
}

/// Remove the properties that aren't in a list. Symbols stay, because no
/// script can name them.
fn restrict(path: &str, names: &str, context: &mut Context) -> JsResult<()> {
    let object = at(path, context)?;
    let known: Vec<_> = names.split_whitespace().collect();
    for key in object.own_property_keys(context)? {
        let PropertyKey::String(name) = &key else {
            continue;
        };
        let name = name.to_std_string_lossy();
        // The names of this binding begin with an underscore.
        if !known.contains(&name.as_str()) && !name.starts_with("__script") {
            // The constants of a later edition can't be deleted as they are.
            object.insert_property(key.clone(), hidden(JsValue::undefined()));
            object.delete_property_or_throw(key, context)?;
        }
    }
    for name in known.iter().filter_map(|name| name.strip_prefix('!')) {
        let what = path.trim_end_matches(".prototype");
        guard(&object, name, &format!("{what}.{name}"), context);
    }
    Ok(())
}

/// The value that the script has given to a property of this binding. The
/// property stays what it is, because the engine doesn't expect that a setter
/// replaces its own property.
type Replaced = Gc<GcRefCell<Option<JsValue>>>;

/// Define a property that the script can replace.
fn define_replaceable(
    object: &JsObject,
    name: JsString,
    get: NativeFunction,
    replaced: Replaced,
    context: &mut Context,
) {
    let set = NativeFunction::from_copy_closure_with_captures(
        |this, values, (holder, name, replaced), _| {
            // An assignment to an heir would need a property of its own.
            let heir = this
                .as_object()
                .filter(|this| !JsObject::equals(this, holder));
            if heir.is_some() {
                let what = format!("An assignment to {}", name.to_std_string_lossy());
                return Err(stop_unavailable(&what));
            }
            *replaced.borrow_mut() = Some(argument(values, 0));
            Ok(JsValue::undefined())
        },
        (object.clone(), name.clone(), replaced),
    );
    object.insert_property(
        name,
        PropertyDescriptor::builder()
            .get(get.to_js_function(context.realm()))
            .set(set.to_js_function(context.realm()))
            .enumerable(false)
            .configurable(true),
    );
}

/// A property that stops the script when it is read. The script can still
/// give it a value of its own.
fn guard(object: &JsObject, name: &str, what: &str, context: &mut Context) {
    let replaced = Replaced::default();
    let get = NativeFunction::from_copy_closure_with_captures(
        |_, _, (what, replaced), _| {
            let value = replaced.borrow().clone();
            value.ok_or_else(|| stop_unavailable(&what.to_std_string_lossy()))
        },
        (JsString::from(what), replaced.clone()),
    );
    define_replaceable(object, JsString::from(name), get, replaced, context);
}

// ------------------------------------------------------------ bound variables

/// The object of a variable that the script can also assign to.
struct Bound<const RECORD: bool>(JsValue);

/// Give the script an object under a name. In Nashorn the object isn't a
/// property of the global object, and a variable of the script hides it.
pub(crate) fn bind<const RECORD: bool>(
    name: &JsString,
    object: &JsObject,
    binding: Binding,
    context: &mut Context,
) {
    let global = context.global_object();
    match binding {
        // A direct write skips the checks of an assignment in the script.
        Binding::Read => {
            global.insert_property(name.clone(), hidden(object.clone().into()));
        }
        Binding::Assigned => {
            let first = context
                .insert_data(Bound::<RECORD>(object.clone().into()))
                .is_none();
            if first {
                let replaced = Replaced::default();
                let get = NativeFunction::from_copy_closure_with_captures(
                    |_, _, replaced: &Replaced, context| {
                        let bound = || context.get_data::<Bound<RECORD>>();
                        let value = replaced.borrow().clone();
                        Ok(value
                            .or_else(|| bound().map(|bound| bound.0.clone()))
                            .unwrap_or_default())
                    },
                    replaced.clone(),
                );
                define_replaceable(&global, name.clone(), get, replaced, context);
            }
        }
        Binding::Declared => {}
    }
}

// ------------------------------------------------------------------ functions

/// Nashorn's print writes its arguments to the standard output. It leaves out
/// the space as long as the line is empty.
fn print(_: &JsValue, values: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut line = String::new();
    for value in values {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&value.to_string(context)?.to_std_string_lossy());
    }
    line.push('\n');
    // Java's PrintWriter also ignores a failure of the standard output.
    let _ = std::io::stdout().lock().write_all(line.as_bytes());
    Ok(JsValue::undefined())
}

/// Java.from copies a Java array or collection to a script array.
fn java_from(_: &JsValue, values: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let object = argument(values, 0);
    if object.is_null_or_undefined() {
        return ().into_script(context);
    }
    match elements(&object, context)? {
        Some(items) => Ok(object_array(items, context)),
        None => Err(type_error(
            "Java.from requires a Java array or a Java collection",
        )),
    }
}

/// How many texts the script has evaluated.
struct Evaluated(usize);

/// The argument of `eval` in the form that the engine can run.
fn evaluated_source(_: &JsValue, values: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let value = argument(values, 0);
    let Some(text) = value.as_string() else {
        return Ok(value);
    };
    // Each text has a variable of its own, because the script can evaluate a
    // text inside of another one.
    let number = context.get_data::<Evaluated>().map_or(0, |known| known.0);
    context.insert_data(Evaluated(number + 1));
    let result = format!("{RESULT}{number}");
    let global = context.global_object();
    global.insert_property(
        JsString::from(result.as_str()),
        hidden(JsValue::undefined()),
    );
    match prepare_evaluated(&text.to_std_string_lossy(), &result) {
        Ok(text) => Ok(JsString::from(text).into()),
        Err(Unfit::Syntax(message)) => Err(JsNativeError::syntax().with_message(message).into()),
        Err(Unfit::Unavailable(message) | Unfit::Deep(message)) => Err(stop(message)),
    }
}

/// Functions of Object that accept no Java object, and Array.isArray, which
/// doesn't take a List for an array.
fn object_functions(context: &mut Context) -> JsResult<()> {
    let object = at("Object", context)?;
    for name in [
        "defineProperties",
        "defineProperty",
        "freeze",
        "getOwnPropertyDescriptor",
        "getOwnPropertyNames",
        "getPrototypeOf",
        "isExtensible",
        "isFrozen",
        "isSealed",
        "keys",
        "preventExtensions",
        "seal",
        "setPrototypeOf",
    ] {
        let function = function_of(&object, name, context)?;
        let checked = NativeFunction::from_copy_closure_with_captures(
            |this, values, (name, function): &(JsString, JsFunction), context| {
                let value = argument(values, 0);
                if !is_java(&value) {
                    return function.call(this, values, context);
                }
                if *name == js_string!("getPrototypeOf") {
                    return Ok(JsValue::null());
                }
                let text = value.to_string(context)?.to_std_string_lossy();
                Err(type_error(format!("{text} is not an Object")))
            },
            (JsString::from(name), function),
        );
        object.insert_property(
            JsString::from(name),
            hidden(checked.to_js_function(context.realm()).into()),
        );
    }
    let array = at("Array", context)?;
    define(
        &array,
        "isArray",
        |_, values, _| {
            let value = argument(values, 0);
            let array = value.as_object().is_some_and(|object| object.is_array());
            Ok((array && !is_java(&value)).into())
        },
        context,
    );
    Ok(())
}

/// Whether Nashorn treats a Java array like one of the script. For the others,
/// such as `byte[]`, their elements are objects that equal no value.
fn is_like_array(class: &str) -> bool {
    matches!(class, "[I" | "[D") || class.starts_with("[L")
}

/// Do what Nashorn does when a function of Array.prototype gets a Java object,
/// or stop.
fn check_array_functions(context: &mut Context) -> JsResult<()> {
    let prototype = at("Array.prototype", context)?;
    for name in ARRAY_FUNCTIONS {
        let function = function_of(&prototype, name, context)?;
        let checked = NativeFunction::from_copy_closure_with_captures(
            |this, values, (name, function): &(JsString, JsFunction), context| {
                let name = name.to_std_string_lossy();
                let class = this.as_object().and_then(|object| class_of(&object));
                let Some(class) = class else {
                    if map_entries(this, context)?.is_some() {
                        match name.as_str() {
                            "slice" => return Ok(JsValue::undefined()),
                            "join" => return Ok(js_string!().into()),
                            "lastIndexOf" | "map" | "pop" | "push" | "shift" | "sort"
                            | "splice" | "toLocaleString" | "unshift" => {
                                let what = format!("Array.prototype.{name} for a map");
                                return Err(stop_unavailable(&what));
                            }
                            _ => {}
                        }
                    }
                    return function.call(this, values, context);
                };
                let like_array = is_like_array(class.name);
                let same = match name.as_str() {
                    "indexOf" if !like_array => return Ok((-1).into()),
                    "slice" if !like_array => return Ok(JsValue::undefined()),
                    "toString" if !like_array => true,
                    "indexOf" | "slice" => true,
                    // The engine takes the function `join` of the object, which
                    // a Java array doesn't have.
                    "toString" => {
                        let join = at("Array.prototype", context)?;
                        let join = function_of(&join, "join", context)?;
                        return join.call(this, &[], context);
                    }
                    "join" | "map" => class.indexed,
                    _ => false,
                };
                if same {
                    function.call(this, values, context)
                } else {
                    let what = format!("Array.prototype.{name} for {}", class.name);
                    Err(stop_unavailable(&what))
                }
            },
            (JsString::from(*name), function),
        );
        prototype.insert_property(
            JsString::from(*name),
            hidden(checked.to_js_function(context.realm()).into()),
        );
    }
    Ok(())
}

fn is_java(value: &JsValue) -> bool {
    value
        .as_object()
        .is_some_and(|object| class_of(&object).is_some())
}

pub(super) fn function_of(
    object: &JsObject,
    name: &str,
    context: &mut Context,
) -> JsResult<JsFunction> {
    object
        .get(JsString::from(name), context)?
        .as_function()
        .ok_or_else(|| type_error(format!("Missing built-in function {name}")))
}

/// Replace a built-in function by one that gets it as its third argument.
pub(super) fn wrap(
    object: &JsObject,
    name: &str,
    around: fn(&JsValue, &[JsValue], &JsFunction, &mut Context) -> JsResult<JsValue>,
    context: &mut Context,
) -> JsResult<()> {
    let inner = function_of(object, name, context)?;
    // A script can inspect a built-in even when we wrap it more than once.
    let length = inner
        .get(js_string!("length"), context)?
        .to_length(context)?;
    let function = NativeFunction::from_copy_closure_with_captures(
        move |this, values, inner: &JsFunction, context| around(this, values, inner, context),
        inner,
    );
    let function = FunctionObjectBuilder::new(context.realm(), function)
        .name(JsString::from(name))
        .length(length as usize)
        .build();
    object.insert_property(JsString::from(name), hidden(function.into()));
    Ok(())
}

// ----------------------------------------------------------------- last match

/// What RegExp remembers of the last successful match.
struct LastMatch {
    input: JsString,
    start: usize,
    /// The match and its groups.
    groups: Vec<JsValue>,
}

/// While this is present, RegExp doesn't remember a match.
struct Paused;

/// Run a function whose matches Nashorn doesn't remember.
fn keep_last_match<T>(
    context: &mut Context,
    run: impl FnOnce(&mut Context) -> JsResult<T>,
) -> JsResult<T> {
    if !uses(context).last_match {
        return run(context);
    }
    let outer = context.insert_data(Paused).is_none();
    let result = run(context);
    if outer {
        context.remove_data::<Paused>();
    }
    result
}

/// RegExp.$1 and its like, which the engine doesn't have. Only a script that
/// mentions them pays for it.
fn remember_matches(context: &mut Context) -> JsResult<()> {
    let prototype = at("RegExp.prototype", context)?;
    wrap(
        &prototype,
        "exec",
        |this, values, search, context| {
            let found = search.call(this, values, context)?;
            let object = found.as_object();
            if let Some(object) = object.filter(|_| !context.has_data::<Paused>()) {
                let input = object.get(js_string!("input"), context)?;
                let start = object.get(js_string!("index"), context)?;
                let known = LastMatch {
                    input: input.to_string(context)?,
                    start: start.to_length(context)? as usize,
                    groups: elements(&found, context)?.unwrap_or_default(),
                };
                context.insert_data(known);
            }
            Ok(found)
        },
        context,
    )?;
    let strings = at("String.prototype", context)?;
    wrap(
        &strings,
        "replace",
        |this, values, replace, context| {
            keep_last_match(context, |context| replace.call(this, values, context))
        },
        context,
    )?;
    let class = at("RegExp", context)?;
    let groups = (1..=9).map(|number| format!("${number}"));
    for name in groups.chain(LAST_MATCH.iter().map(|name| (*name).to_owned())) {
        let get = NativeFunction::from_copy_closure_with_captures(
            |_, _, name, context| Ok(last_match(&name.to_std_string_lossy(), context)),
            JsString::from(name.as_str()),
        );
        class.insert_property(
            JsString::from(name),
            PropertyDescriptor::builder()
                .get(get.to_js_function(context.realm()))
                .enumerable(false)
                .configurable(true),
        );
    }
    Ok(())
}

fn last_match(name: &str, context: &Context) -> JsValue {
    let empty = || js_string!("").into();
    let Some(known) = context.get_data::<LastMatch>() else {
        return if name == "multiline" {
            false.into()
        } else {
            empty()
        };
    };
    let length = known
        .groups
        .first()
        .and_then(JsValue::as_string)
        .map_or(0, |text| text.len());
    let part = |from: usize, to: usize| known.input.slice(from, to).into();
    match name {
        "multiline" => false.into(),
        "input" => known.input.clone().into(),
        "lastMatch" => part(known.start, known.start + length),
        "leftContext" => part(0, known.start),
        "rightContext" => part(known.start + length, known.input.len()),
        "lastParen" => match known.groups.last() {
            Some(last) if known.groups.len() > 1 => last.clone(),
            _ => empty(),
        },
        _ => {
            let number = name[1..].parse().unwrap_or(0);
            known.groups.get(number).cloned().unwrap_or_else(empty)
        }
    }
}
