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

//! Stateful ECMAScript predicates. Each filter has its own Boa realm and parsed
//! script. Header and record values cross the boundary as data, never as source.
//! No JVM, host objects, network functions or filesystem module loader are installed.
//! Only run trusted scripts. Loop limits do not provide process isolation.
#![allow(non_snake_case)]

use crate::htsjdk::samtools::util::RuntimeScriptException as Error;
use boa_engine::{js_string, module::IdleModuleLoader, Context, JsObject, JsValue, Script, Source};
use serde_json::Value;
use std::{cell::RefCell, fs::File, io::Read, path::Path, rc::Rc};

type Result<T> = std::result::Result<T, Error>;
type SampleReader = (boa_engine::NativeFunction, fn(&JsValue) -> Option<Error>);

/// Observe whether a lazy field was used. When preparing the field failed,
/// also track whether that exact exception escaped the predicate. Catching
/// it and throwing another error is distinguishable.
pub(super) struct DeferredGetter<'a> {
    pub(super) class: Option<&'static str>,
    pub(super) message: Option<&'a str>,
    /// First uses of the adapter's lazy accessors, in call order. Each
    /// nonzero nibble denotes one accessor, earliest in the low bits.
    pub(super) access_order: u32,
    pub(super) escaped: bool,
    /// The adapter can associate an opaque exception with a native
    /// accessor. Only the identity of the escaping object is inspected.
    pub(super) failed_getter: Option<u32>,
}

/// Common implementation for SAM and VCF predicates.
/// Use a separate instance per worker to preserve script-local state.
pub struct AbstractJavascriptFilter {
    context: RefCell<Context>,
    script: Script,
    key: String,
    header: JsValue,
    wrap_record: JsObject,
}
fn error(e: impl std::fmt::Display) -> Error {
    Error::withMessage(e.to_string())
}

impl AbstractJavascriptFilter {
    pub const DEFAULT_HEADER_KEY: &'static str = "header";
    /// The adapter supplies wrapHeader(data) and wrapRecord(data, header).
    /// Its local helper functions are isolated from the user's global bindings.
    pub fn new(script: &str, header: Value, key: &str, adapter: &'static str) -> Result<Self> {
        let mut context = Context::builder()
            .module_loader(Rc::new(IdleModuleLoader))
            .build()
            .map_err(error)?;
        context
            .runtime_limits_mut()
            .set_loop_iteration_limit(10_000_000);
        let code =
            format!("(function(){{\n{HELPERS}\n{adapter}\nreturn [wrapHeader,wrapRecord];\n}})()");
        let wrappers = context
            .eval(Source::from_bytes(&code))
            .map_err(error)?
            .as_object()
            .ok_or_else(|| error("Missing script bindings"))?;
        let wrap_header = wrappers
            .get(0u32, &mut context)
            .map_err(error)?
            .as_callable()
            .ok_or_else(|| error("Missing header adapter"))?;
        let wrap_record = wrappers
            .get(1u32, &mut context)
            .map_err(error)?
            .as_callable()
            .ok_or_else(|| error("Missing record adapter"))?;
        let raw = JsValue::from_json(&header, &mut context).map_err(error)?;
        let header = wrap_header
            .call(&JsValue::undefined(), &[raw], &mut context)
            .map_err(error)?;
        context
            .global_object()
            .set(
                js_string!(Self::DEFAULT_HEADER_KEY),
                header.clone(),
                true,
                &mut context,
            )
            .map_err(error)?;
        let script =
            Script::parse(Source::from_bytes(script), None, &mut context).map_err(|err| {
                Error::withMessageAndCause(
                    "Script error in input",
                    std::io::Error::new(std::io::ErrorKind::InvalidData, err.to_string()),
                )
            })?;
        Ok(Self {
            context: RefCell::new(context),
            script,
            key: key.to_owned(),
            header,
            wrap_record,
        })
    }
    pub fn fromReader(
        mut reader: impl Read,
        header: Value,
        key: &str,
        adapter: &'static str,
    ) -> Result<Self> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).map_err(Error::withCause)?;
        Self::new(&String::from_utf8_lossy(&bytes), header, key, adapter)
    }
    pub fn fromFile(
        path: impl AsRef<Path>,
        header: Value,
        key: &str,
        adapter: &'static str,
    ) -> Result<Self> {
        Self::fromReader(
            File::open(path).map_err(Error::withCause)?,
            header,
            key,
            adapter,
        )
    }
    pub fn getHeaderKey(&self) -> &'static str {
        Self::DEFAULT_HEADER_KEY
    }
    pub fn getRecordKey(&self) -> &str {
        &self.key
    }
    /// A numeric result is converted with Java Number.intValue semantics.
    /// In particular, a truthy object, a string, or a nonzero number other
    /// than one after truncation is not a match.
    pub fn accept(&self, record: Value) -> Result<bool> {
        self.evaluate(record, None, None)
    }

    pub(super) fn accept_with_getter(
        &self,
        record: Value,
        deferred: &mut DeferredGetter<'_>,
        read_arrays: boa_engine::NativeFunction,
    ) -> Result<bool> {
        self.evaluate(record, Some((deferred, read_arrays)), None)
    }

    pub(crate) fn accept_with_samples(
        &self,
        record: Value,
        samples: boa_engine::NativeFunction,
        recover: fn(&JsValue) -> Option<Error>,
    ) -> Result<bool> {
        self.evaluate(record, None, Some((samples, recover)))
    }

    fn evaluate(
        &self,
        record: Value,
        deferred: Option<(&mut DeferredGetter<'_>, boa_engine::NativeFunction)>,
        samples: Option<SampleReader>,
    ) -> Result<bool> {
        let mut context = self.context.try_borrow_mut().map_err(error)?;
        let raw = JsValue::from_json(&record, &mut context).map_err(error)?;
        let mut args = [
            raw,
            self.header.clone(),
            JsValue::undefined(),
            JsValue::undefined(),
        ];
        // The SAM adapter receives a deferred getter marker and a reader
        // for this record's byte arrays. Neither is exposed as a global.
        let mut observation = None;
        let recover = samples.as_ref().map(|(_, recover)| *recover);
        let count = if let Some((status, read_arrays)) = deferred {
            let failure = status
                .class
                .map(|name| serde_json::json!({"name": name, "message": status.message}));
            args[2] = JsValue::from_json(
                &serde_json::json!({
                    "accessed": false, "order": 0, "failure": failure, "lookup": null
                }),
                &mut context,
            )
            .map_err(error)?;
            let state = args[2]
                .as_object()
                .ok_or_else(|| error("Missing deferred getter state"))?;
            let marker = state
                .get(js_string!("failure"), &mut context)
                .map_err(error)?;
            observation = Some((status, state, marker));
            args[3] = read_arrays.to_js_function(context.realm()).into();
            4
        } else if let Some((read, _)) = samples {
            args[2] = read.to_js_function(context.realm()).into();
            3
        } else {
            2
        };
        let wrapped = self
            .wrap_record
            .call(&JsValue::undefined(), &args[..count], &mut context)
            .map_err(error)?;
        context
            .global_object()
            .set(js_string!(self.key.as_str()), wrapped, true, &mut context)
            .map_err(error)?;
        let evaluation = self.script.evaluate(&mut context);
        if let Some((status, state, marker)) = observation {
            status.access_order = state
                .get(js_string!("order"), &mut context)
                .map_err(error)?
                .as_number()
                .unwrap_or_default() as u32;
            if let Some(thrown) = evaluation.as_ref().err().and_then(|err| err.as_opaque()) {
                status.escaped = status.class.is_some() && thrown.strict_equals(&marker);
                if let Some(lookup) = state
                    .get(js_string!("lookup"), &mut context)
                    .map_err(error)?
                    .as_callable()
                {
                    status.failed_getter = lookup
                        .call(
                            &JsValue::undefined(),
                            std::slice::from_ref(thrown),
                            &mut context,
                        )
                        .map_err(error)?
                        .as_number()
                        .map(|key| key as u32);
                }
            }
        }
        // Only recover a native error if the same object escaped the script.
        if let (Some(recover), Err(e)) = (recover, &evaluation) {
            if let Some(cause) = e.as_opaque().and_then(recover) {
                return Err(cause);
            }
        }
        let value = evaluation.map_err(error)?;
        Ok(value
            .as_boolean()
            .unwrap_or_else(|| value.as_number().is_some_and(|number| number as i32 == 1)))
    }
}

const HELPERS: &str = r#"
function method(obj,key,func) {
    if (!Object.prototype.hasOwnProperty.call(obj,key))
        Object.defineProperty(obj,key,{value:func,writable:true,enumerable:false,configurable:true});
}
function javaList(a) {
    if(a==null)return null;
    method(a,'size',()=>a.length);
    method(a,'isEmpty',()=>a.length===0);
    method(a,'get',function(i) {
        if(!Number.isInteger(i)||i<0||i>=a.length) throw new RangeError('Index out of bounds: '+i);
        return a[i];
    });
    method(a,'contains',x=>a.includes(x));
    method(a,'toArray',()=>a.slice());
    // Count the backing list without materializing lazy sequence or genotype
    // wrappers. A terminal operation consumes this stream, not the list.
    method(a,'stream',()=>{
        let consumed=false;
        return {count:()=>{
            if(consumed)throw new Error('stream has already been operated upon or closed');
            consumed=true;
            return a.length;
        }};
    });
    method(a,'iterator',()=>{let i=0;return {hasNext:()=>i<a.length,next:()=>a.get(i++)};});
    method(a,'toString',()=>'['+a.join(', ')+']');
    return a;
}
function javaMap(m) {
    if(m==null)return null;
    const keys=Object.keys(m), values=keys.map(k=>m[k]);
    const present=k=>keys.includes(String(k));
    method(m,'get',k=>present(k)?m[k]:null);
    method(m,'getOrDefault',(k,d)=>present(k)?m[k]:d);
    method(m,'containsKey',present);
    method(m,'keySet',()=>javaList(keys.slice()));
    method(m,'values',()=>javaList(values.slice()));
    method(m,'isEmpty',()=>keys.length===0);
    method(m,'size',()=>keys.length);
    return m;
}
method(String.prototype,'equals',function(x){return typeof x==='string'&&String(this)===x;});
method(String.prototype,'equalsIgnoreCase',function(x){return typeof x==='string'&&String(this).toLowerCase()===x.toLowerCase();});
method(String.prototype,'contains',function(x){return String(this).includes(x);});
method(String.prototype,'matches',function(x){return new RegExp('^(?:'+x+')$').test(String(this));});
"#;
