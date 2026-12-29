//! String.matches, replaceAll and replaceFirst with the patterns of
//! java.util.regex.
//!
//! These are the only methods of a text that take a Java pattern in a script.
//! `split`, `replace`, `match` and `search` exist in ECMAScript 5.1 too, and
//! Nashorn prefers them, also for a text that a method of Java has returned.
//! They and RegExp stay with the script engine. A RegExp that a script gives to
//! one of the three methods arrives as its text, such as `/a/g`.

use super::host::{no_such_method, stop, Argument, Exception, IntoScript, Raw, Text};
use boa_engine::{Context, JsError, JsResult, JsString, JsValue};
use java_behavior::regex::{Failure, Pattern};
use std::{collections::HashMap, rc::Rc};

pub(super) const METHODS: &[(&str, Raw)] = &[
    ("matches", |this, values, context| {
        let [pattern] = given("matches", values, context)?;
        let pattern = compiled(pattern, context)?;
        let text = whole(&this.to_string(context)?)?;
        match pattern.matches(&text) {
            Ok(found) => Ok(found.is_some().into()),
            Err(failure) => Err(thrown(failure, context)),
        }
    }),
    ("replaceAll", |this, values, context| {
        let [pattern, replacement] = given("replaceAll", values, context)?;
        let pattern = compiled(pattern, context)?;
        let text = whole(&this.to_string(context)?)?;
        let result = match replacement {
            Some(replacement) => pattern.replace_all(&text, &whole(&replacement)?),
            // Java only looks at the replacement when it has found something.
            None => match pattern.find_all(&text) {
                Ok(found) if !found.is_empty() => return Err(null(context)),
                found => found.map(|_| text),
            },
        };
        match result {
            Ok(text) => text.into_script(context),
            Err(failure) => Err(thrown(failure, context)),
        }
    }),
    ("replaceFirst", |this, values, context| {
        let [pattern, replacement] = given("replaceFirst", values, context)?;
        let pattern = compiled(pattern, context)?;
        let text = whole(&this.to_string(context)?)?;
        let Some(replacement) = replacement else {
            return Err(null(context));
        };
        match pattern.replace_first(&text, &whole(&replacement)?) {
            Ok(text) => text.into_script(context),
            Err(failure) => Err(thrown(failure, context)),
        }
    }),
];

/// The patterns that the script has used.
#[derive(Default)]
struct Patterns(HashMap<JsString, Rc<Pattern>>);
const MOST_PATTERNS: usize = 1000;

/// Compile a pattern, unless the script has used it before.
fn compiled(pattern: Option<JsString>, context: &mut Context) -> JsResult<Rc<Pattern>> {
    let Some(pattern) = pattern else {
        return Err(null(context));
    };
    let known = context
        .get_data::<Patterns>()
        .and_then(|patterns| patterns.0.get(&pattern));
    if let Some(known) = known {
        return Ok(Rc::clone(known));
    }
    let new = match Pattern::compile(&whole(&pattern)?) {
        Ok(new) => Rc::new(new),
        Err(failure) => return Err(thrown(failure, context)),
    };
    let mut patterns = context.remove_data::<Patterns>().unwrap_or_default();
    if patterns.0.len() >= MOST_PATTERNS {
        patterns.0.clear();
    }
    patterns.0.insert(pattern, Rc::clone(&new));
    context.insert_data(*patterns);
    Ok(new)
}

/// The arguments of the type String, or none for null.
fn given<const COUNT: usize>(
    method: &str,
    values: &[JsValue],
    context: &mut Context,
) -> JsResult<[Option<JsString>; COUNT]> {
    if values.len() != COUNT {
        return Err(no_such_method("java.lang.String", method));
    }
    let mut texts = [const { None }; COUNT];
    for (text, value) in texts.iter_mut().zip(values) {
        *text = match value.as_string() {
            Some(text) => Some(text),
            None => Text::read(value, context)?.0.map(JsString::from),
        };
    }
    Ok(texts)
}

/// The text for the patterns, which know whole characters only.
fn whole(text: &JsString) -> JsResult<String> {
    text.to_std_string()
        .map_err(|_| beyond("a text has half of a surrogate pair"))
}

/// End the script where the result isn't known. It must not get another one.
fn beyond(reason: &str) -> JsError {
    stop(format!(
        "This is beyond the limits of matches, replaceAll and replaceFirst: {reason}"
    ))
}

/// The exception of Java. A failure without a class is a limit of the patterns.
fn thrown(failure: Failure, context: &mut Context) -> JsError {
    if failure.class.is_empty() {
        return beyond(&failure.message);
    }
    Exception::new(failure.class, failure.message).throw(context)
}

fn null(context: &mut Context) -> JsError {
    Exception::without_message("java.lang.NullPointerException").throw(context)
}
