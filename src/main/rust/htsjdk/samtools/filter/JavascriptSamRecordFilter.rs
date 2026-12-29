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

//! JavaScript predicates for SAM records. A script sees the record and the
//! header as objects with the methods of HTSJDK. The setters of the record
//! change the record that the caller goes on with, as in HTSJDK.
#![allow(non_snake_case)]

use super::{
    script::{
        alignment::{header_object, MISSING},
        distant::Engine,
        host::instance,
        record::Record,
    },
    AbstractJavascriptFilter, SamRecordFilter, ScriptException,
};
use crate::htsjdk::samtools::{
    util::RuntimeScriptException, SAMAttributeError, SAMFileHeader, SAMRecord, SAMRecordError,
};
use std::{fs::File, io::Read, path::Path, sync::Arc};

type Result<T> = std::result::Result<T, RuntimeScriptException>;

pub struct JavascriptSamRecordFilter {
    engine: Engine<SAMRecord, (SAMRecord, Result<bool>)>,
}

impl JavascriptSamRecordFilter {
    pub const DEFAULT_HEADER_KEY: &'static str = AbstractJavascriptFilter::DEFAULT_HEADER_KEY;

    pub fn new(script: &str, header: &SAMFileHeader) -> Result<Self> {
        // SAMFileHeader.clone in Java writes and parses the header, which
        // changes its version. The script has to see the original.
        Self::withSharedHeader(script, &Arc::new(header.duplicate()))
    }
    /// Records that refer to the same header return the script's header object.
    pub fn withSharedHeader(script: &str, header: &Arc<SAMFileHeader>) -> Result<Self> {
        let (script, header) = (script.to_owned(), Arc::clone(header));
        let create = move |limit| {
            AbstractJavascriptFilter::new(&script, "record", MISSING, limit, |context| {
                header_object(&header, context)
            })
        };
        let answer = |engine: &AbstractJavascriptFilter, mut record| {
            let outcome = decide(engine, &mut record);
            (record, outcome)
        };
        let engine = Engine::new(create, answer)?;
        Ok(Self { engine })
    }
    pub fn fromReader(reader: impl Read, header: &SAMFileHeader) -> Result<Self> {
        Self::new(&AbstractJavascriptFilter::read(reader)?, header)
    }
    pub fn fromFile(path: impl AsRef<Path>, header: &SAMFileHeader) -> Result<Self> {
        let file = File::open(path).map_err(RuntimeScriptException::withCause)?;
        Self::fromReader(file, header)
    }
    pub fn getHeaderKey(&self) -> &'static str {
        Self::DEFAULT_HEADER_KEY
    }
    pub fn getRecordKey(&self) -> &'static str {
        "record"
    }

    /// Test a record that the script can also change. An error leaves the
    /// changes that the script had made before.
    pub fn tryFilterOutMut(&self, record: &mut SAMRecord) -> Result<bool> {
        match &self.engine {
            Engine::Here(engine) => decide(engine, record),
            Engine::There(engine) => {
                let (changed, outcome) = engine.ask(std::mem::take(record));
                *record = changed;
                outcome
            }
        }
    }

    /// Test a copy of the record. Changes that the script makes are lost.
    pub fn tryFilterOut(&self, record: &SAMRecord) -> Result<bool> {
        self.tryFilterOutMut(&mut record.clone())
    }
    pub fn tryFilterOutPair(&self, first: &SAMRecord, second: &SAMRecord) -> Result<bool> {
        Ok(self.tryFilterOut(first)? && self.tryFilterOut(second)?)
    }
}

/// Whether the filter removes a record. The script can change it.
fn decide(engine: &AbstractJavascriptFilter, record: &mut SAMRecord) -> Result<bool> {
    let subject = std::mem::take(record);
    let size = 1024 + 4 * subject.getReadLength().max(0) as usize;
    let mut released = None;
    let outcome = engine.accept(
        size,
        |context| instance(Record::new(subject, engine.changes_elements()), context),
        |object, context| released = Record::release(object, context),
    );
    if let Some(subject) = released {
        *record = subject;
    }
    outcome.map(|(accepted, ())| !accepted)
}

fn record_error(error: RuntimeScriptException) -> SAMRecordError {
    let cause = error.getCause();
    if let Some(record) = cause.and_then(|cause| cause.downcast_ref::<SAMRecordError>()) {
        return record.clone();
    }
    if let Some(attribute) = cause.and_then(|cause| cause.downcast_ref::<SAMAttributeError>()) {
        return attribute.clone().into();
    }
    let thrown = |class_name, message: Option<&str>| {
        let message = message.map(str::to_owned);
        SAMRecordError::from(SAMAttributeError::Binary {
            class_name,
            message,
        })
    };
    let outer = thrown(error.getClassName(), error.getMessage());
    match cause.and_then(|cause| cause.downcast_ref::<ScriptException>()) {
        Some(inner) => {
            let again = inner.getCause();
            let mut cause = thrown(inner.getClassName(), Some(inner.getMessage()));
            if let Some(again) = again {
                let again = thrown(again.getClassName(), again.getMessage());
                cause = SAMRecordError::Caused(Box::new((cause, again)));
            }
            SAMRecordError::Caused(Box::new((outer, cause)))
        }
        None => outer,
    }
}

impl SamRecordFilter for JavascriptSamRecordFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> std::result::Result<bool, SAMRecordError> {
        self.tryFilterOut(record).map_err(record_error)
    }
    fn filterOutMut(
        &mut self,
        record: &mut SAMRecord,
    ) -> std::result::Result<bool, SAMRecordError> {
        self.tryFilterOutMut(record).map_err(record_error)
    }
    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> std::result::Result<bool, SAMRecordError> {
        self.tryFilterOutPair(first, second).map_err(record_error)
    }
}
