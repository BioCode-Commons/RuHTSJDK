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

//! JavaScript predicates for variant records. A script sees the record and
//! the header as objects with the methods of HTSJDK. It can't change them.
#![allow(non_snake_case)]
use super::{
    super::{VariantContext, VariantContextError},
    script::{
        Header, Variant, COMPOUND_MISSING, GENOTYPES_MISSING, HEADER_MISSING, INFO_MISSING,
        LIKELIHOODS_MISSING,
    },
    VariantContextFilter,
};
use crate::htsjdk::{
    samtools::{
        filter::{
            script::{distant::Engine, host::instance, Missing},
            AbstractJavascriptFilter,
        },
        util::RuntimeScriptException as Error,
    },
    variant::vcf::VCFHeader,
};
use std::{fs::File, io::Read, path::Path, rc::Rc};

type Result<T> = std::result::Result<T, Error>;

const MISSING: &[Missing] = &[
    ("VCFHeader", HEADER_MISSING),
    ("VCFCompoundHeaderLine", COMPOUND_MISSING),
    ("CommonInfo", INFO_MISSING),
    ("GenotypesContext", GENOTYPES_MISSING),
    ("GenotypeLikelihoods", LIKELIHOODS_MISSING),
];

pub struct JavascriptVariantFilter {
    engine: Engine<VariantContext, Result<bool>>,
}
impl JavascriptVariantFilter {
    pub const DEFAULT_HEADER_KEY: &'static str = AbstractJavascriptFilter::DEFAULT_HEADER_KEY;

    pub fn new(script: &str, header: &VCFHeader) -> Result<Self> {
        let (script, header) = (script.to_owned(), header.clone());
        let create = move |limit| {
            AbstractJavascriptFilter::new(&script, "variant", MISSING, limit, |context| {
                instance(Header::new(Rc::new(header.clone())), context)
            })
        };
        let answer = |engine: &AbstractJavascriptFilter, record| decide(engine, &Rc::new(record));
        let engine = Engine::new(create, answer)?;
        Ok(Self { engine })
    }
    pub fn fromReader(reader: impl Read, header: &VCFHeader) -> Result<Self> {
        Self::new(&AbstractJavascriptFilter::read(reader)?, header)
    }
    pub fn fromFile(path: impl AsRef<Path>, header: &VCFHeader) -> Result<Self> {
        Self::fromReader(File::open(path).map_err(Error::withCause)?, header)
    }
    pub fn getHeaderKey(&self) -> &'static str {
        Self::DEFAULT_HEADER_KEY
    }
    pub fn getRecordKey(&self) -> &'static str {
        "variant"
    }

    pub fn tryTest(&self, record: &VariantContext) -> Result<bool> {
        self.tryTestShared(&Rc::new(record.clone()))
    }
    /// Test a record without copying it. The script may keep the record, so
    /// the caller shares the ownership.
    pub fn tryTestShared(&self, record: &Rc<VariantContext>) -> Result<bool> {
        match &self.engine {
            Engine::Here(engine) => decide(engine, record),
            Engine::There(engine) => engine.ask(VariantContext::clone(record)),
        }
    }
}

fn decide(engine: &AbstractJavascriptFilter, record: &Rc<VariantContext>) -> Result<bool> {
    let size =
        2048 + 128 * record.getAttributes().len() + 512 * record.getNSamples().max(0) as usize;
    let subject = Rc::clone(record);
    engine
        .accept(
            size,
            |context| instance(Variant::new(subject), context),
            |_, _| (),
        )
        .map(|(accepted, ())| accepted)
}

impl VariantContextFilter for JavascriptVariantFilter {
    fn test(&self, record: &VariantContext) -> std::result::Result<bool, VariantContextError> {
        self.tryTest(record).map_err(|e| {
            e.getCause()
                .and_then(|cause| cause.downcast_ref::<VariantContextError>())
                .cloned()
                .unwrap_or_else(|| {
                    VariantContextError::new("java.lang.RuntimeException", e.to_string())
                })
        })
    }
}
