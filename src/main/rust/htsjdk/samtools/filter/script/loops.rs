//! Loops over the properties and the elements of an object.

use super::{
    collections::{elements, map_entries, object_array},
    host::{argument, class_of, define, type_error},
    source,
};
use boa_engine::{Context, JsObject, JsResult, JsString, JsValue, Source};

/// The names or the values of the properties of an object, also of inherited
/// ones. Nashorn collects them before the loop starts, so it doesn't notice
/// what the loop changes.
const PROPERTIES: &str = r"(function (object, values) {
    var items = [];
    for (var key in object) {
        if (key.slice(0, 8) !== '__script') items.push(values ? object[key] : key);
    }
    return items;
})";

struct Properties(JsObject);

/// The values of `for each (x in object)`.
fn loop_values(_: &JsValue, values: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let object = argument(values, 0);
    if let Some(entries) = map_entries(&object, context)? {
        let items = entries
            .keys()
            .iter()
            .map(|key| Ok(entries.value(key, context)?.unwrap_or_default()))
            .collect::<JsResult<Vec<_>>>()?;
        return Ok(object_array(items, context));
    }
    if is_java(&object) {
        let items = elements(&object, context)?.unwrap_or_default();
        return Ok(object_array(items, context));
    }
    properties(object, true, context)
}

/// The keys of `for (x in object)`. A List or an array counts in numbers.
fn loop_keys(_: &JsValue, values: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let object = argument(values, 0);
    if let Some(entries) = map_entries(&object, context)? {
        let keys = entries
            .keys()
            .into_iter()
            .map(|key| JsString::from(key).into())
            .collect();
        return Ok(object_array(keys, context));
    }
    if is_java(&object) {
        let indexed = object
            .as_object()
            .and_then(|object| class_of(&object))
            .is_some_and(|class| class.indexed);
        let count = if indexed {
            elements(&object, context)?.map_or(0, |items| items.len())
        } else {
            0
        };
        let keys = (0..count as i32).map(JsValue::from).collect();
        return Ok(object_array(keys, context));
    }
    properties(object, false, context)
}

fn is_java(value: &JsValue) -> bool {
    value
        .as_object()
        .is_some_and(|object| class_of(&object).is_some())
}

fn properties(object: JsValue, values: bool, context: &mut Context) -> JsResult<JsValue> {
    let function = context
        .get_data::<Properties>()
        .map(|properties| properties.0.clone())
        .ok_or_else(|| type_error("Missing loop function"))?;
    function.call(&JsValue::undefined(), &[object, values.into()], context)
}

/// Compile the function for objects of the script.
pub(super) fn install(context: &mut Context) -> JsResult<()> {
    let function = context
        .eval(Source::from_bytes(PROPERTIES))?
        .as_object()
        .ok_or_else(|| type_error("Missing loop function"))?;
    context.insert_data(Properties(function));
    Ok(())
}

/// Define what the rewritten loops call.
pub(super) fn install_globals(context: &mut Context) {
    let global = context.global_object();
    define(&global, source::VALUES, loop_values, context);
    define(&global, source::KEYS, loop_keys, context);
}
