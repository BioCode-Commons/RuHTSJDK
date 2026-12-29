/*
 * The MIT License
 *
 * Copyright (c) 2015 Pierre Lindenbaum @yokofakun Institut du Thorax - Nantes - France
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

//! Stateful ECMAScript predicates on Boa. Each filter has its own context, and
//! the script is parsed and compiled once. The header and the record are host
//! objects that read the Rust value when the script calls a method.
//! No JVM, network functions or filesystem module loader are installed.
//! Only run trusted scripts. Loop limits do not provide process isolation.
#![allow(non_snake_case)]

use super::script::{
    bind,
    distant::Refusal,
    host::{take_back, Exception},
    install_globals, prepare, Hooks, Missing, Texts, Uses,
};
use crate::htsjdk::samtools::util::RuntimeScriptException as Error;
use boa_engine::{
    builtins::error::Error as JsErrorData,
    error::{EngineError, RuntimeLimitError},
    js_string,
    module::IdleModuleLoader,
    Context, JsError, JsObject, JsResult, JsString, JsValue, Script, Source,
};
use std::{
    cell::{Cell, RefCell},
    io::Read,
    path::Path,
    rc::Rc,
};

type Result<T> = std::result::Result<T, Error>;

/// Records whose script objects have not been collected yet keep their data.
/// The collector of the engine sees only the small objects, so the filter
/// asks for a collection after this many bytes of record data.
const RETAINED_BYTES: usize = 32 << 20;

/// The name of the script in the messages of Java and of the engine.
const NAME: &str = "<eval>";

/// Common implementation for SAM and VCF predicates.
/// Use a separate instance per worker to preserve script-local state.
pub struct AbstractJavascriptFilter {
    context: RefCell<Context>,
    script: Script,
    key: JsString,
    uses: Uses,
    texts: Texts,
    retained: Cell<usize>,
}

impl AbstractJavascriptFilter {
    pub const DEFAULT_HEADER_KEY: &'static str = "header";

    /// Compile the script and bind the header. `missing` names the methods of
    /// the bound classes that a script can't call. A script that uses one of
    /// them, or a Java class, is an error here, before any record is read. So
    /// is one that needs more than `limit` KB of the stack.
    pub(crate) fn new(
        source: &str,
        key: &str,
        missing: &[Missing],
        limit: usize,
        header: impl FnOnce(&mut Context) -> JsObject,
    ) -> std::result::Result<Self, Refusal> {
        let prepared = prepare(source, key, missing, limit)?;
        let mut context = Context::builder()
            .module_loader(Rc::new(IdleModuleLoader))
            .host_hooks(Rc::new(Hooks))
            .build()
            .map_err(setup_error)?;
        let limits = context.runtime_limits_mut();
        limits.set_loop_iteration_limit(10_000_000);
        // Nashorn gets to a depth of about 1000 with the usual stack of Java.
        limits.set_recursion_limit(2000);
        limits.set_stack_size_limit(200_000);
        install_globals(prepared.uses, &mut context).map_err(setup_error)?;
        let header = header(&mut context);
        let name = js_string!(Self::DEFAULT_HEADER_KEY);
        bind::<false>(&name, &header, prepared.uses.header, &mut context);
        let functions = parse(&prepared.functions, &mut context)?;
        let script = parse(&prepared.text, &mut context)?;
        functions.evaluate(&mut context).map_err(setup_error)?;
        Ok(Self {
            context: RefCell::new(context),
            script,
            key: JsString::from(key),
            uses: prepared.uses,
            texts: Texts {
                source: source.to_owned(),
                run: [prepared.text, prepared.functions],
            },
            retained: Cell::new(0),
        })
    }

    /// Read a script like java.io.FileReader does with UTF-8.
    pub(crate) fn read(mut reader: impl Read) -> Result<String> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).map_err(Error::withCause)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The error for a text that isn't a script.
    pub(crate) fn syntax_error(message: String) -> Error {
        Error::withMessageAndCause("Script error in input", ScriptException::new(message))
    }

    /// Whether the script can assign to an element of an array.
    pub(crate) fn changes_elements(&self) -> bool {
        self.uses.element_changes
    }

    pub fn getHeaderKey(&self) -> &'static str {
        Self::DEFAULT_HEADER_KEY
    }

    /// Evaluate the script for one record. `size` estimates the memory that
    /// the record occupies. `after` runs with the record's object even if the
    /// script failed.
    ///
    /// A numeric result is converted with Java's Number.intValue. A truthy
    /// object, a string, or a number other than one after truncation is not a
    /// match.
    pub(crate) fn accept<T>(
        &self,
        size: usize,
        record: impl FnOnce(&mut Context) -> JsObject,
        after: impl FnOnce(&JsObject, &mut Context) -> T,
    ) -> Result<(bool, T)> {
        let mut context = self
            .context
            .try_borrow_mut()
            .map_err(|error| Error::withMessage(error.to_string()))?;
        let context = &mut *context;
        let object = record(context);
        let evaluation = self.evaluate(&object, context);
        let kept = after(&object, context);
        self.collect(size);
        let value = evaluation.map_err(|error| self.script_error(&error, context))?;
        let accepted = value
            .as_boolean()
            .unwrap_or_else(|| value.as_number().is_some_and(|number| number as i32 == 1));
        Ok((accepted, kept))
    }

    fn evaluate(&self, record: &JsObject, context: &mut Context) -> JsResult<JsValue> {
        bind::<true>(&self.key, record, self.uses.record, context);
        let result = self.script.evaluate(context);
        if !self.uses.element_changes {
            return result;
        }
        let unchanged = take_back(context);
        result.and_then(|value| unchanged.map(|()| value))
    }

    fn collect(&self, size: usize) {
        let retained = self.retained.get() + size;
        if retained < RETAINED_BYTES {
            self.retained.set(retained);
        } else {
            self.retained.set(0);
            boa_gc::force_collect();
        }
    }
}

fn parse(source: &str, context: &mut Context) -> Result<Script> {
    let source = Source::from_bytes(source).with_path(Path::new(NAME));
    Script::parse(source, None, context)
        .map_err(|error| AbstractJavascriptFilter::syntax_error(error.to_string()))
}

/// What the engine finds wrong with a script, or what the script has thrown.
#[derive(Debug)]
pub(crate) struct ScriptException {
    message: String,
    /// The exception of Java that the script has thrown again.
    cause: Option<Error>,
}

impl ScriptException {
    fn new(message: String) -> Self {
        Self {
            message,
            cause: None,
        }
    }
    pub(crate) fn getCause(&self) -> Option<&Error> {
        self.cause.as_ref()
    }
    pub(crate) fn getClassName(&self) -> &'static str {
        "javax.script.ScriptException"
    }
    pub(crate) fn getMessage(&self) -> &str {
        &self.message
    }
}
impl std::fmt::Display for ScriptException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ScriptException {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_ref().map(|cause| cause as _)
    }
}

fn setup_error(error: JsError) -> Error {
    Error::withMessage(error.to_string())
}

/// The line and column of each function that an error has left, the last call first. The engine only
/// shows them in the text of the error, where lines such as `    at name (<eval>:3:14)` follow the
/// message. A native function and a text for `eval` have no such place.
fn places_of(error: &JsError) -> Vec<Option<(usize, usize)>> {
    let text = error.to_string();
    let calls = text.lines().rev();
    let calls = calls.take_while(|line| line.starts_with("    at "));
    let place = |call: &str| {
        let (_, place) = call.strip_suffix(')')?.rsplit_once(" (")?;
        let place = place.strip_prefix(NAME)?.strip_prefix(':')?;
        let (line, column) = place.split_once(':')?;
        Some((line.parse().ok()?, column.parse().ok()?))
    };
    let mut places: Vec<_> = calls.map(place).collect();
    places.reverse();
    places
}

/// Whether the engine knows the place of an error. It does for calls and for
/// `throw`. For most others it shows the last place that it knows.
fn is_placed(error: &JsError) -> bool {
    error
        .as_native()
        .is_none_or(|error| error.message().starts_with("not a c"))
}

/// The exception for a script that has ended with `text`, at a place such as ` in <eval> at line
/// number 3`. `cause` is the exception of Java that it has thrown again.
fn failure(text: &str, place: &str, cause: Option<Error>) -> Error {
    let message = format!("{text}{place}");
    Error::withCause(ScriptException { message, cause }).of_class("java.lang.RuntimeException")
}

/// The text of a thrown object of the script. Java's engine doesn't call its function `toString`. An
/// object with an error as its prototype has the text of an error, and a list of Java its own.
fn plain(object: &JsObject, context: &Context) -> Option<&'static str> {
    if object.is_array() {
        let arrays = context.intrinsics().constructors().array().prototype();
        return (object.prototype() == Some(arrays)).then_some("[object Array]");
    }
    let mut above = std::iter::successors(object.prototype(), JsObject::prototype);
    let is_plain = object.is_ordinary() && !above.any(|object| object.is::<JsErrorData>());
    is_plain.then_some("[object Object]")
}

impl AbstractJavascriptFilter {
    /// Report what ended the script. An exception of a Java method passes through the engine as it
    /// is. One of an HTSJDK method also keeps its type, so that the caller sees the same error as
    /// without a script. Of the others, `accept` makes a `RuntimeException`, also of an exception
    /// that the script has caught and thrown again.
    fn script_error(&self, error: &JsError, context: &mut Context) -> Error {
        let line = places_of(error).into_iter().flatten().next();
        let line = line.map(|(line, _)| line);
        if let Some(EngineError::Panic(reason)) = error.as_engine() {
            let place = line.map_or_else(String::new, |line| format!("Line {line}: "));
            return Error::withMessage(format!("{place}{}", reason.message()));
        }
        if let Some(EngineError::RuntimeLimit(limit)) = error.as_engine() {
            if !matches!(limit, RuntimeLimitError::LoopIteration) {
                return Error::withOptionalMessageAndCause(None, None)
                    .of_class("java.lang.StackOverflowError");
            }
        }
        if let Some((text, line)) = self.named(error) {
            return failure(&text, &format!(" in {NAME} at line number {line}"), None);
        }
        let known = line.map_or_else(String::new, |line| {
            let later = if is_placed(error) { "" } else { " or later" };
            format!(" in {NAME} at line number {line}{later}")
        });
        let Some(thrown) = error.as_opaque() else {
            let text = match (error.as_native(), error.as_engine()) {
                (Some(error), _) => format!("{}: {}", error.kind(), error.message()),
                (None, Some(error)) => error.to_string(),
                (None, None) => error.to_string(),
            };
            return failure(&text, &known, None);
        };
        let innermost = places_of(error).into_iter().next().flatten();
        let place = |any: bool| {
            let (line, column) = innermost?;
            let (line, column) = self.texts.thrown(line, column, any)?;
            Some(format!(
                " in {NAME} at line number {line} at column number {column}"
            ))
        };
        let object = thrown.as_object();
        if let Some(object) = &object {
            if let Some(exception) = object.downcast_ref::<Exception>() {
                let cause = exception.cause();
                let same = Error::withOptionalMessageAndCause(exception.message(), cause)
                    .of_class(exception.class());
                return match place(false) {
                    Some(place) => failure(&exception.describe_error(), &place, Some(same)),
                    None => same,
                };
            }
        }
        let text = object.as_ref().and_then(|object| plain(object, context));
        let text = text.map_or_else(
            || match thrown.to_string(context) {
                Ok(text) => text.to_std_string_lossy(),
                Err(_) => error.to_string(),
            },
            str::to_owned,
        );
        failure(&text, &place(true).unwrap_or(known), None)
    }

    /// The text of an error that names a part of the script, and its line. The engine leaves the
    /// name out, or doesn't know the line.
    fn named(&self, error: &JsError) -> Option<(String, usize)> {
        let native = error.as_native()?;
        let message = native.message();
        let creates = message == "not a constructor";
        if creates || message == "not a callable function" {
            let (line, column) = places_of(error).into_iter().next()??;
            let (callee, line) = self.texts.callee(creates, line, column)?;
            return Some((
                format!("{}: {callee} is not a function", native.kind()),
                line,
            ));
        }
        let name = message.strip_suffix(" is not defined")?;
        let line = self.texts.name(name)?;
        Some((
            format!("{}: \"{name}\" is not defined", native.kind()),
            line,
        ))
    }
}
