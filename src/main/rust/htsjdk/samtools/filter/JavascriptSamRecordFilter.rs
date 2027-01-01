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

//! JavaScript SAM filtering through read-only data snapshots. The script
//! runs in the shared JavaScript engine without access to host objects.
//! Record and header mutations, Java reflection, Java classes, and external
//! resources are not exposed. Only the supplied reader or file is read.
#![allow(non_snake_case)]

use super::{
    abstract_javascript_filter::DeferredGetter, AbstractJavascriptFilter, SamRecordFilter,
};
use crate::htsjdk::samtools::{
    util::RuntimeScriptException, Cigar, SAMAttributeError, SAMFileHeader, SAMFlag, SAMRecord,
    SAMRecordAttributes, SAMRecordError, SAMTag, SAMTagValue as Tag, ValidationStringency,
};
use serde_json::{json, Value};
use std::{io::Read, path::Path};

type Result<T> = std::result::Result<T, RuntimeScriptException>;

pub struct JavascriptSamRecordFilter {
    engine: AbstractJavascriptFilter,
    header_id: usize,
}

impl JavascriptSamRecordFilter {
    pub const DEFAULT_HEADER_KEY: &'static str = "header";
    pub fn new(script: &str, header: &SAMFileHeader) -> Result<Self> {
        Ok(Self {
            engine: AbstractJavascriptFilter::new(script, header_data(header), "record", ADAPTER)?,
            header_id: std::ptr::from_ref(header) as usize,
        })
    }
    pub fn fromReader(reader: impl Read, header: &SAMFileHeader) -> Result<Self> {
        Ok(Self {
            engine: AbstractJavascriptFilter::fromReader(
                reader,
                header_data(header),
                "record",
                ADAPTER,
            )?,
            header_id: std::ptr::from_ref(header) as usize,
        })
    }
    pub fn fromFile(path: impl AsRef<Path>, header: &SAMFileHeader) -> Result<Self> {
        Ok(Self {
            engine: AbstractJavascriptFilter::fromFile(
                path,
                header_data(header),
                "record",
                ADAPTER,
            )?,
            header_id: std::ptr::from_ref(header) as usize,
        })
    }
    pub fn getHeaderKey(&self) -> &'static str {
        Self::DEFAULT_HEADER_KEY
    }
    pub fn getRecordKey(&self) -> &'static str {
        "record"
    }
    pub(crate) fn tryFilterOut(&self, record: &SAMRecord) -> Result<bool> {
        // The ID is only compared in Rust and never sent to the interpreter.
        let header = match record.getHeader() {
            None => Value::Null,
            Some(h) if std::ptr::from_ref(h) as usize == self.header_id => Value::Bool(true),
            Some(h) => header_data(h),
        };
        // Either CG or the two-element sentinel can cause the first getter
        // to initialize both caches. Snapshot the two possible orders on
        // independent copies, leaving both original caches untouched.
        let shadow = snapshot(record);
        let name_error = shadow.getReadNameLength().err();
        let tags_pending = shadow.hasPendingBinaryAttributes();
        let cigar_error = shadow.getCigarOrNull().err();
        let cigar_reads_tags = tags_pending && !shadow.hasPendingBinaryAttributes();
        let tag_error = shadow.tryGetBinaryAttributes().err();
        let tags_succeed_after_cigar = tag_error.is_none();
        let (pending, tags_resolve_cigar) = if tags_pending && cigar_error.is_some() {
            let tags_first = snapshot(record);
            let error = tags_first.tryGetBinaryAttributes().err();
            (error, tags_first.getCigarOrNull().is_ok())
        } else {
            (tag_error, false)
        };
        let cigar_failure = cigar_error.as_ref().map(|err| {
            // A malformed opcode remains undecodable. A failed expansion
            // of CG or strict validation leaves a CIGAR installed on retry.
            json!({
                "name":err.className(), "message":err.getMessageOrNull(),
                "repeat":shadow.getCigarOrNull().is_err(),
                "length":snapshot(record).getCigarLength().is_err(),
                "text":snapshot(record).tryGetCigarString().is_err()
            })
        });
        let mut status = DeferredGetter {
            class: pending.as_ref().map(SAMAttributeError::className),
            message: pending
                .as_ref()
                .and_then(SAMAttributeError::getMessageOrNull),
            access_order: 0,
            escaped: false,
            failed_getter: None,
        };
        let (mut data, arrays) = record_data(&shadow, header, record.getValidationStringency());
        // isUnsignedArrayAttribute inspects the current list without
        // initializing the BAM tag cache. Its null-list error is independent
        // of the requested tag, even if decoding would produce many tags.
        let null_list = if tags_pending || shadow.getBinaryAttributes().is_none() {
            SAMRecordAttributes::new()
                .isUnsignedArrayAttribute(SAMTag::NM)
                .err()
                .map(|e| json!({"name":e.className(),"message":e.getMessageOrNull()}))
        } else {
            None
        };
        data["lazy"] = json!({
            "cigar":cigar_failure, "cigarReadsTags":cigar_reads_tags,
            "tagsResolveCigar":tags_resolve_cigar, "tagsSucceedAfterCigar":tags_succeed_after_cigar,
            "tagsPending":tags_pending, "nullList":null_list,
            "nameError":name_error.as_ref().map(|e|json!({
                "name":e.className(),"message":e.getMessageOrNull(),"restores":name_restore(record)
            })),
            "initialSize":record.getAttributesBinarySize()
        });
        let outcome = self
            .engine
            .accept_with_getter(data, &mut status, arrays.reader());
        // A caught signedness error may be rethrown after another getter
        // has populated the list. Resolve its cause at the original state.
        let unsigned_before = status
            .failed_getter
            .filter(|key| key >> 16 == 5)
            .and_then(|key| record.isUnsignedArrayAttribute(key as i16).err());
        // Commit only the actual reads, including ones caught by the
        // script. Never replay the predicate or expose native objects.
        let mut order = status.access_order;
        let mut tag_cause = None;
        let mut cigar_cause = None;
        while order != 0 {
            let failure = match order & 15 {
                1 => {
                    tag_cause = record.tryGetBinaryAttributes().err();
                    None
                }
                2 => record.getCigarOrNull().err(),
                3 => record.getCigarLength().err(),
                4 => record.tryGetCigarString().err(),
                5 => {
                    let _ = record.getReadName();
                    None
                }
                6 => {
                    // Only a record without a valid declared length
                    // needs to load the sequence through this getter.
                    let _ = record.getReadLength();
                    None
                }
                7 => {
                    let _ = record.getReadBases();
                    None
                }
                8 => {
                    let _ = record.getBaseQualities();
                    None
                }
                _ => None,
            };
            if cigar_cause.is_none() {
                cigar_cause = failure;
            }
            order >>= 4;
        }
        fn script_error(
            msg: Option<&str>,
            cause: impl std::error::Error + Send + Sync + 'static,
        ) -> RuntimeScriptException {
            match msg {
                Some(m) => RuntimeScriptException::withMessageAndCause(m, cause),
                None => RuntimeScriptException::withCause(cause),
            }
        }
        if let Some(pending) = pending.as_ref().filter(|_| status.escaped) {
            return Err(script_error(
                pending.getMessageOrNull(),
                tag_cause.unwrap_or_else(|| pending.clone()),
            ));
        }
        let failure = match status.failed_getter.map(|key| key >> 16) {
            Some(4) => cigar_cause.or(cigar_error),
            Some(7) => name_error,
            Some(8) => record.getReadString().err(),
            Some(9) => record.getBaseQualityString().err(),
            Some(10) => record.getOriginalBaseQualities().err(),
            Some(11) => record.tryGetReadName().err(),
            Some(12) => record.tryGetReadBases().err(),
            Some(13) => record.tryGetBaseQualities().err(),
            _ => None,
        };
        if let Some(failure) = failure {
            let message = failure.getMessageOrNull().map(str::to_owned);
            return Err(script_error(message.as_deref(), failure));
        }
        if let Some(failure) = unsigned_before.or_else(|| {
            status
                .failed_getter
                .and_then(|key| attribute_failure(record, key))
        }) {
            let message = failure.getMessageOrNull().map(str::to_owned);
            return Err(script_error(message.as_deref(), failure));
        }
        outcome.map(|accepted| !accepted)
    }
    pub(crate) fn tryFilterOutPair(&self, first: &SAMRecord, second: &SAMRecord) -> Result<bool> {
        Ok(self.tryFilterOut(first)? && self.tryFilterOut(second)?)
    }
}
fn snapshot(record: &SAMRecord) -> SAMRecord {
    let mut copy = record.clone();
    // Emit lenient diagnostics only when the original getter is committed.
    if copy.getValidationStringency() == ValidationStringency::LENIENT {
        copy.setValidationStringency(ValidationStringency::SILENT);
    }
    copy
}
// A null name setter invalidates the BAM name-length shortcut. Until
// getReadName runs (possibly during CIGAR validation), the length getter
// observes a null field. Only records in that state need these probes.
fn name_restore(record: &SAMRecord) -> [bool; 4] {
    std::array::from_fn(|index| {
        let mut probe = record.clone();
        if probe.getValidationStringency() == ValidationStringency::LENIENT {
            // Follow the validation path without emitting a second warning.
            probe.setValidationStringency(ValidationStringency::STRICT);
        }
        match index {
            0 => {
                let _ = probe.tryGetBinaryAttributes();
            }
            1 => {
                let _ = probe.getCigarOrNull();
            }
            2 => {
                let _ = probe.getCigarLength();
            }
            _ => {
                let _ = probe.tryGetCigarString();
            }
        }
        probe.getReadNameLength().is_ok()
    })
}
// The adapter packs the native getter number above the two-byte SAM tag.
// Obtain the typed native cause for this getter without replaying the script.
fn attribute_failure(record: &SAMRecord, key: u32) -> Option<SAMAttributeError> {
    let tag = key as i16;
    match key >> 16 {
        0 => record.getByteAttribute(tag).err(),
        1 => record.getShortAttribute(tag).err(),
        2 => record.getIntegerAttribute(tag).err(),
        3 => record.getUnsignedIntegerAttribute(tag).err(),
        6 => record.isUnsignedArrayAttribute(tag).err(),
        _ => None,
    }
}
fn record_error(error: RuntimeScriptException) -> SAMRecordError {
    if let Some(record) = error
        .getCause()
        .and_then(|cause| cause.downcast_ref::<SAMRecordError>())
    {
        return record.clone();
    }
    if let Some(attribute) = error
        .getCause()
        .and_then(|cause| cause.downcast_ref::<SAMAttributeError>())
    {
        return attribute.clone().into();
    }
    SAMAttributeError::Runtime(error.getMessage().unwrap_or_default().to_owned()).into()
}
impl SamRecordFilter for JavascriptSamRecordFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> std::result::Result<bool, SAMRecordError> {
        self.tryFilterOut(record).map_err(record_error)
    }
    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> std::result::Result<bool, SAMRecordError> {
        self.tryFilterOutPair(first, second).map_err(record_error)
    }
}

// Carry getter errors as data so an unused getter cannot reject a record.
fn checked<T, E: std::fmt::Display>(
    input: std::result::Result<T, E>,
    convert: impl FnOnce(T) -> Value,
) -> Value {
    match input {
        Ok(value) => convert(value),
        Err(e) => json!({"error":e.to_string()}),
    }
}
fn checked_read<T>(
    input: std::result::Result<T, SAMRecordError>,
    convert: impl FnOnce(T) -> Value,
) -> Value {
    match input {
        Ok(value) => convert(value),
        Err(e) => json!({"error":e.className(),"message":e.getMessageOrNull()}),
    }
}
fn header_data(h: &SAMFileHeader) -> Value {
    // Scripts written for older releases can still call this header accessor.
    #[allow(deprecated)]
    let legacy = h.getTextHeader();
    let dict = h.getSequenceDictionary();
    let sequences=dict.getSequences().iter().map(|s|json!({
        "name":s.getSequenceName(),"length":s.getSequenceLength(),"index":s.getSequenceIndex(),
        "aliases":s.getAlternativeSequenceNames(),"attrs":s.getAttributes(),"text":s.getSAMString()
    })).collect::<Vec<_>>();
    let groups=h.getReadGroups().iter().map(|g|json!({
        "id":g.getId(),"attrs":g.getAttributes(),"text":g.getSAMString(),"barcodes":g.getBarcodes(),
        "median":checked(g.getPredictedMedianInsertSize(),|v|json!(v)),
        "runDate":checked(g.getRunDate(), |date| date.map_or(Value::Null, |d| {
            json!({"millis":d.getTime(),"text":d.toString()})
        }))
    })).collect::<Vec<_>>();
    let programs = h
        .getProgramRecords()
        .iter()
        .map(|p| {
            json!({
                "id":p.getId(),"attrs":p.getAttributes(),"text":p.getSAMString()
            })
        })
        .collect::<Vec<_>>();
    json!({
        "version":h.getVersion(),"creator":h.getCreator(),"text":h.getSAMString(),"legacy":legacy,
        "attrs":h.getAttributes(),"comments":h.getComments(),"sort":[h.getSortOrder().name(),h.getSortOrder().ordinal()],
        "group":[h.getGroupOrder().name(),h.getGroupOrder().ordinal()],"length":dict.getReferenceLength(),
        "sequenceCount":sequences.len(),"sequenceData":Value::Array(sequences).to_string(),
        "programs":programs,"groups":groups
    })
}
fn signed(bytes: &[u8]) -> Value {
    Value::Array(bytes.iter().map(|&b| Value::from(b as i8)).collect())
}
// JSON cannot distinguish a nonfinite float from null. Only typed float
// fields use these strings. A normal SAM string with the same spelling
// remains a string throughout the adapter.
fn float_data(value: f32) -> Value {
    if value.is_nan() {
        json!("NaN")
    } else if value == f32::INFINITY {
        json!("Infinity")
    } else if value == f32::NEG_INFINITY {
        json!("-Infinity")
    } else if value == 0.0 && value.is_sign_negative() {
        json!("-0")
    } else {
        json!(value)
    }
}
fn tag_data(value: &Tag) -> Value {
    match value {
        Tag::Byte(v) => json!(v),
        Tag::Short(v) => json!(v),
        Tag::Integer(v) => json!(v),
        Tag::Long(v) => json!(v),
        Tag::Float(v) => float_data(*v),
        Tag::Character(c) => json!(String::from_utf16_lossy(&[*c])),
        Tag::String(s) => json!(s),
        Tag::ByteArray(a) => a.read(signed),
        Tag::ShortArray(a) => a.read(|v| json!(v)),
        Tag::IntArray(a) => a.read(|v| json!(v)),
        Tag::FloatArray(a) => a.read(|v| Value::Array(v.iter().copied().map(float_data).collect())),
    }
}
fn cigar_data(cigar: &Cigar) -> Value {
    let elements = cigar
        .getCigarElements()
        .iter()
        .map(|e| {
            let op = e.getOperator();
            json!([
                e.getLength(),
                op.toString(),
                op.enumToBinary(),
                op.consumesReadBases(),
                op.consumesReferenceBases(),
                op.isClipping(),
                op.isIndel(),
                op.isIndelOrSkippedRegion(),
                op.isAlignment(),
                op.isPadding()
            ])
        })
        .collect::<Vec<_>>();
    json!({
        "text":cigar.toString(),"read":cigar.getReadLength(),"reference":cigar.getReferenceLength(),
        "padded":cigar.getPaddedReferenceLength(),"left":cigar.isLeftClipped(),"right":cigar.isRightClipped(),"elements":elements
    })
}
// A saved getter must keep its record, even after the predicate advances.
// These snapshots contain only native Rust values, never Boa objects.
// Build the JS arrays and maps only when the adapter requests them.
#[derive(boa_gc::Trace, boa_gc::Finalize)]
struct ReadArrays {
    bases: Option<Vec<u8>>,
    qualities: Option<Vec<u8>>,
    flags: i32,
    #[unsafe_ignore_trace]
    attributes: Value,
    #[unsafe_ignore_trace]
    cigar: Value,
    #[unsafe_ignore_trace]
    blocks: Value,
}

impl ReadArrays {
    fn sam_flags(&self) -> Value {
        let values = SAMFlag::values()
            .iter()
            .copied()
            .filter(|f| f.isSet(self.flags))
            .map(|f| {
                json!([
                    f.name(),
                    f.ordinal(),
                    f.intValue(),
                    f.getLabel(),
                    f.getDescription()
                ])
            })
            .collect::<Vec<_>>();
        Value::Array(values)
    }

    fn reader(self) -> boa_engine::NativeFunction {
        use boa_engine::{object::builtins::JsArray, JsValue, NativeFunction};
        NativeFunction::from_copy_closure_with_captures(
            |_, args, arrays, context| {
                if let Some(field) = args.first().and_then(JsValue::as_string) {
                    let value = if field == boa_engine::js_string!("attributes") {
                        &arrays.attributes
                    } else if field == boa_engine::js_string!("cigar") {
                        &arrays.cigar
                    } else if field == boa_engine::js_string!("blocks") {
                        &arrays.blocks
                    } else {
                        return JsValue::from_json(&arrays.sam_flags(), context);
                    };
                    return JsValue::from_json(value, context);
                }
                let bytes = if args.first().and_then(JsValue::as_boolean) == Some(true) {
                    &arrays.qualities
                } else {
                    &arrays.bases
                };
                let Some(bytes) = bytes else {
                    return Ok(JsValue::null());
                };
                let values = bytes.iter().map(|&b| JsValue::from(i32::from(b as i8)));
                Ok(JsArray::from_iter(values, context).into())
            },
            self,
        )
    }
}

fn record_data(r: &SAMRecord, header: Value, policy: ValidationStringency) -> (Value, ReadArrays) {
    let attrs = r
        .getBinaryAttributes()
        .into_iter()
        .flat_map(|head| head.iter())
        .map(|node| {
            let key = SAMTag::makeStringTag(node.tag()).unwrap_or_default();
            // Number.longValue() converts floats before the narrower
            // range test. Decimal text retains exact saturated long values
            // in diagnostics beyond the ECMAScript safe integer range.
            let as_long = match node.value() {
                Tag::Float(value) => Some((*value as i64).to_string()),
                _ => None,
            };
            Value::Array(vec![
                Value::from(key),
                tag_data(node.value()),
                Value::from(node.value().className()),
                Value::from(node.isUnsignedArray()),
                Value::from(as_long),
            ])
        })
        .collect::<Vec<_>>();
    let cigar = checked(r.getCigarOrNull(), |v| v.map_or(Value::Null, cigar_data));
    let blocks = checked(r.getAlignmentBlocks(), |values| {
        Value::Array(
            values
                .iter()
                .map(|b| json!([b.getReadStart(), b.getReferenceStart(), b.getLength()]))
                .collect(),
        )
    });
    // Move each field into the snapshot once. Nesting an existing Value
    // in json! would serialize every element of its arrays again.
    let mut read = json!({});
    read["name"] = checked_read(r.tryGetReadName(), Value::from);
    read["nameLength"] = checked(r.getReadNameLength(), Value::from);
    read["pairedName"] = Value::from(r.getPairedReadName());
    read["length"] = Value::from(r.getReadLength());
    let bases = match r.tryGetReadBases() {
        Ok(bytes) => bytes.map(<[u8]>::to_vec),
        Err(error) => {
            read["basesError"] =
                json!({"error":error.className(),"message":error.getMessageOrNull()});
            None
        }
    };
    read["string"] = checked_read(r.getReadString(), Value::from);
    let qualities = match r.tryGetBaseQualities() {
        Ok(bytes) => bytes.map(<[u8]>::to_vec),
        Err(error) => {
            read["qualitiesError"] =
                json!({"error":error.className(),"message":error.getMessageOrNull()});
            None
        }
    };
    read["quality"] = checked_read(r.getBaseQualityString(), Value::from);
    read["original"] = checked_read(r.getOriginalBaseQualities(), |q| {
        q.as_deref().map_or(Value::Null, signed)
    });
    let location = json!({
        "name":r.getReferenceName(),"index":checked(r.getReferenceIndex(),Value::from),"contig":r.getContig(),
        "mateName":r.getMateReferenceName(),"mateIndex":checked(r.getMateReferenceIndex(),Value::from),
        "mateStart":r.getMateAlignmentStart(),"insert":r.getInferredInsertSize(),
        "start":r.getAlignmentStart(),"end":checked(r.getAlignmentEnd(),Value::from),
        "left":checked(r.getUnclippedStart(),Value::from),"right":checked(r.getUnclippedEnd(),Value::from)
    });
    let mut data = json!({});
    data["header"] = header;
    data["read"] = read;
    data["location"] = location;
    data["flags"] = Value::from(r.getFlags());
    data["quality"] = Value::from(r.getMappingQuality());
    data["cigarText"] = checked(r.tryGetCigarString(), Value::from);
    data["cigarLength"] = checked(r.getCigarLength(), Value::from);
    data["validation"] = json!([policy.name(), policy.ordinal()]);
    data["attributesSize"] = Value::from(r.getAttributesBinarySize());
    data["text"] = checked(r.getSAMString(), Value::from);
    (
        data,
        ReadArrays {
            bases,
            qualities,
            flags: r.getFlags(),
            attributes: Value::Array(attrs),
            cigar,
            blocks,
        },
    )
}

// These wrappers receive plain data values. No record or header text is
// concatenated into JavaScript source.
const ADAPTER: &str = r#"
function samChecked(x) {
    if (x && typeof x === 'object' && Object.prototype.hasOwnProperty.call(x,'error')) throw new Error(x.error);
    return x;
}
function samBean(object,aliases) {
    for (const key of Object.keys(object)) {
        const fn=object[key];
        if (typeof fn!=='function' || fn.length!==0) continue;
        const name=key.replace(/^(get|is)(?=[A-Z])/,'');
        if (name===key) continue;
        const property=/^[A-Z]{2}/.test(name)?name:name.charAt(0).toLowerCase()+name.slice(1);
        if (aliases) { aliases[aliases.length++]=key; aliases[aliases.length++]=property; }
        if (!(property in object)) Object.defineProperty(object,property,{get:fn});
    }
    return object;
}
function samEnum(name,ordinal,display) {
    return {name:()=>name,ordinal:()=>ordinal,toString:()=>display||name,equals:function(x){return this===x;}};
}
// As in SAMReadGroupRecord, surface a malformed DT only on access and
// return a fresh object for each successful read. Keep the native ISO text.
function samRunDate(value) {
    const date=samChecked(value);
    if(date==null)return null;
    const time=date.millis;
    return samBean({
        getTime:()=>time,toString:()=>date.text,
        equals:d=>d!=null && typeof d.getTime==='function' && time===d.getTime(),
        before:d=>time<d.getTime(),after:d=>time>d.getTime(),
        compareTo:d=>Math.sign(time-d.getTime())
    });
}
function samHeaderFields(obj,fields) {
    const attributes=Object.create(null);
    const entries=javaList(fields.attrs.map(p=>{
        attributes[p[0]]=p[1];
        return {getKey:()=>p[0],getValue:()=>p[1],key:p[0],value:p[1],toString:()=>p[0]+'='+p[1]};
    }));
    obj.getAttribute=k=>Object.prototype.hasOwnProperty.call(attributes,k)?attributes[k]:null;
    obj.getAttributes=()=>entries;
    obj.getSAMString=()=>fields.text;
    return samBean(obj);
}
function wrapHeader(x) {
    // Most predicates never read the dictionary. Retain the same sequence
    // object across index, name, alias and list access without constructing
    // thousands of wrappers for an unused header.
    const parse=JSON.parse, cache=new Map();
    let rows=null, byName=null;
    function data() {
        if (rows===null) rows=parse(x.sequenceData);
        return rows;
    }
    function nameIndex(key) {
        if(byName===null){
            byName=new Map();
            data().forEach((s,i)=>{
                byName.set(s.name,i);
                for(const alias of s.aliases)byName.set(alias,i);
            });
        }
        return byName.get(key);
    }
    function sequence(index) {
        if(!Number.isInteger(index)||index<0||index>=x.sequenceCount)return null;
        if(cache.has(index))return cache.get(index);
        const s=data()[index];
        const aliases=javaList(s.aliases);
        const seq=samHeaderFields({
            getSequenceName:()=>s.name,getSequenceLength:()=>s.length,getSequenceIndex:()=>s.index,
            getContig:()=>s.name,getStart:()=>1,getEnd:()=>s.length,getAlternativeSequenceNames:()=>aliases,
            getAssembly:()=>seq.getAttribute('AS'),getSpecies:()=>seq.getAttribute('SP'),
            getMd5:()=>seq.getAttribute('M5'),getDescription:()=>seq.getAttribute('DS')
        },s);
        cache.set(index,seq);
        return seq;
    }
    let sequences=null;
    function sequenceList() {
        if (sequences===null) {
            const slots=new Array(x.sequenceCount).fill(null);
            sequences=javaList(new Proxy(slots,{
                get(target,k,receiver) {
                    if(typeof k==='string' && /^(0|[1-9][0-9]*)$/.test(k) && +k<target.length)
                        return sequence(+k);
                    return Reflect.get(target,k,receiver);
                }
            }));
        }
        return sequences;
    }
    const dictionary=samBean({
        size:()=>x.sequenceCount,isEmpty:()=>x.sequenceCount===0,getSequences:sequenceList,
        getReferenceLength:()=>x.length,
        getSequence:key=>sequence(typeof key==='number'?key:nameIndex(key)),
        getSequenceIndex:key=>{const i=nameIndex(key);return i===undefined?-1:data()[i].index;}
    });
    const groups=javaList(x.groups.map(g=>{
        const barcodes=g.barcodes===null?null:javaList(g.barcodes);
        const group=samHeaderFields({
            getId:()=>g.id,getReadGroupId:()=>g.id,getBarcodes:()=>barcodes,
            getSample:()=>group.getAttribute('SM'),getLibrary:()=>group.getAttribute('LB'),
            getPlatformUnit:()=>group.getAttribute('PU'),getPlatform:()=>group.getAttribute('PL'),
            getFlowOrder:()=>group.getAttribute('FO'),getKeySequence:()=>group.getAttribute('KS'),
            getSequencingCenter:()=>group.getAttribute('CN'),getDescription:()=>group.getAttribute('DS'),
            getProgramGroup:()=>group.getAttribute('PG'),getPlatformModel:()=>group.getAttribute('PM'),
            getRunDate:()=>samRunDate(g.runDate),
            getPredictedMedianInsertSize:()=>samChecked(g.median)
        },g);
        return group;
    }));
    const programs=javaList(x.programs.map(p=>{
        const program=samHeaderFields({
            getId:()=>p.id,getProgramGroupId:()=>p.id,getProgramName:()=>program.getAttribute('PN'),
            getProgramVersion:()=>program.getAttribute('VN'),getCommandLine:()=>program.getAttribute('CL'),
            getPreviousProgramGroupId:()=>program.getAttribute('PP')
        },p);
        return program;
    }));
    const sort=samEnum(x.sort[0],x.sort[1]),group=samEnum(x.group[0],x.group[1]);
    const comments=javaList(x.comments);
    return samHeaderFields({
        getVersion:()=>x.version,getCreator:()=>x.creator,getTextHeader:()=>x.legacy,getComments:()=>comments,
        getSortOrder:()=>sort,getGroupOrder:()=>group,getSequenceDictionary:()=>dictionary,
        getSequence:dictionary.getSequence,getSequenceIndex:dictionary.getSequenceIndex,
        getReadGroups:()=>groups,getReadGroup:id=>groups.find(g=>g.getId()===id)||null,
        getProgramRecords:()=>programs,getProgramRecord:id=>programs.find(p=>p.getId()===id)||null
    },x);
}
function samCigar(c) {
    if (!c) return null;
    const operators=Object.create(null);
    const elements=javaList(c.elements.map(e=>{
        const sym=e[1];
        if (!operators[sym]) {
            operators[sym]=Object.assign(samEnum(sym==='='?'EQ':sym,e[2],sym),{
                consumesReadBases:()=>e[3],consumesReferenceBases:()=>e[4],isClipping:()=>e[5],
                isIndel:()=>e[6],isIndelOrSkippedRegion:()=>e[7],isAlignment:()=>e[8],isPadding:()=>e[9]
            });
        }
        return samBean({getLength:()=>e[0],getOperator:()=>operators[sym],toString:()=>e[0]+sym});
    }));
    return samBean({
        isEmpty:()=>elements.length===0,numCigarElements:()=>elements.length,
        getCigarElements:()=>elements,getCigarElement:i=>{
            if (i<0 || i>=elements.length) throw new RangeError('CIGAR index out of bounds');
            return elements[i];
        },
        getFirstCigarElement:()=>elements[0]||null,getLastCigarElement:()=>elements[elements.length-1]||null,
        getReferenceLength:()=>c.reference,getReadLength:()=>c.read,getPaddedReferenceLength:()=>c.padded,
        isLeftClipped:()=>c.left,isRightClipped:()=>c.right,isClipped:()=>c.left||c.right,
        containsOperator:op=>elements.some(e=>e.getOperator()===op),toString:()=>c.text
    });
}
// Every record below has the same methods. Resolve JavaBean names once
// per filter. Getters still belong to the individual record and must
// capture its own data, including any deferred access errors.
let recordAliases;
function wrapRecord(x,header,deferred,readArray) {
    let bases,qualities;
    const h=x.header===true?header:x.header===null?null:wrapHeader(x.header);
    const r=x.read,l=x.location,flags=x.flags;
    const paired=mask=>{
        if (!(flags&1)) throw new Error('Inappropriate call if not paired read');
        return !!(flags&mask);
    };
    if (deferred && deferred.failure) {
        const failure=deferred.failure, name=failure.name, message=failure.message;
        failure.getMessage=()=>message;
        failure.toString=()=>message===null?name:name+': '+message;
    }
    // Four bits per distinct accessor, up to eight. Keep the high nibble
    // unsigned when the quality getter is last.
    let seen=0, shift=0, named=false, cigarFailure=x.lazy.cigar, tagFailure=deferred.failure;
    function observe(kind) {
        if (!(seen & (1<<kind))) {
            seen |= 1<<kind;
            deferred.order = (deferred.order | (kind<<shift)) >>> 0;
            shift += 4;
            if (kind===5 || (kind<=4 && x.lazy.nameError && x.lazy.nameError.restores[kind-1])) named=true;
        }
    }
    function readTags() {
        if (!deferred.accessed) {
            observe(1);
            deferred.accessed=true;
            if (x.lazy.tagsResolveCigar) cigarFailure=null;
            if (tagFailure) throw tagFailure;
        }
    }
    function readCigar(kind=2) {
        observe(kind);
        if (kind===3 && (!cigarFailure || !cigarFailure.length)) return;
        if (kind===4 && cigarFailure && !cigarFailure.text) return;
        if (x.lazy.cigarReadsTags) deferred.accessed=true;
        if (x.lazy.tagsSucceedAfterCigar) tagFailure=null;
        if (cigarFailure) {
            const failure=cigarFailure;
            if (!failure.repeat) cigarFailure=null;
            rejectGetter(4<<16,failure.name,failure.message);
        }
    }
    function nameLength() {
        const error=x.lazy.nameError;
        if (error && (!named || r.name===null)) rejectGetter(7<<16,error.name,error.message);
        return samChecked(r.nameLength);
    }
    function checkedRead(value,kind) {
        if (value && typeof value==='object' && Object.prototype.hasOwnProperty.call(value,'error'))
            rejectGetter(kind<<16,value.error,value.message);
        return value;
    }
    function readString() {
        observe(7);
        return checkedRead(r.string,8);
    }
    function qualityString() {
        observe(8);
        return checkedRead(r.quality,9);
    }
    function originalQualities() {
        readTags();
        const a=checkedRead(r.original,10);
        // The OQ string is decoded into a fresh array on every call.
        return a===null?null:a.slice();
    }
    function samText() {
        // Match SAMTextWriter even if one of these getters throws.
        observe(5);
        readCigar(4);
        readString();
        qualityString();
        readTags();
        return samChecked(x.text);
    }
    function floatValue(v) {
        switch(v) {
            case 'NaN': return 0/0;
            case 'Infinity': return 1/0;
            case '-Infinity': return -1/0;
            case '-0': return -0;
            default: return v;
        }
    }
    let tagIndex, attrs;
    function attributes(){
        if(attrs)return attrs;
        tagIndex=Object.create(null);
        attrs=javaList(readArray('attributes').map(a=>{
            if(a[2]==='java.lang.Float')a[1]=floatValue(a[1]);
            else if(a[2]==='[F')a[1]=a[1].map(floatValue);
            tagIndex[a[0]]=a;
            return {tag:a[0],value:a[1]};
        }));
        return attrs;
    }
    function tag(key){
        if (typeof key==='number')key=String.fromCharCode(key&255,(key>>>8)&255);
        if (typeof key!=='string' || key.length!==2) throw new Error('Invalid SAM tag');
        readTags();
        attributes();
        return tagIndex[key]||null;
    }
    const get=(key,kind,sign)=>{
        const a=tag(key);
        if(!a)return null;
        if(kind && kind!==a[2])throw new Error('Unexpected SAM attribute type for '+key);
        if(sign!==undefined && sign!==a[3])throw new Error('Incorrect array signedness for '+key);
        return a[1];
    };
    let getterFailures;
    function rejectGetter(code,name,message) {
        const exception={name,message,getMessage:()=>message,toString:()=>message===null?name:name+': '+message};
        if(!getterFailures) {
            getterFailures=new WeakMap();
            deferred.lookup=thrown=>getterFailures.get(thrown);
        }
        getterFailures.set(exception,code);
        throw exception;
    }
    function unsignedArray(key) {
        key=String(key);
        if (key.length!==2) throw new Error('Invalid SAM tag');
        // Java inspects mAttributes directly. This getter can fail before
        // the first ordinary tag read, without touching a deferred list.
        const before=!deferred.accessed;
        const code=((before?5:6)<<16)|(key.charCodeAt(1)<<8)|key.charCodeAt(0);
        if ((before && x.lazy.tagsPending) || attributes().length===0) {
            const error=x.lazy.nullList;
            rejectGetter(code,error.name,error.message);
        }
        const entry=tagIndex[key];
        if (!entry) rejectGetter(code,'htsjdk.samtools.SAMException','Tag '+key+' is not present in this SAMRecord');
        return entry[3];
    }
    function rejectInteger(kind,key,message) {
        const name=kind===3?'htsjdk.samtools.SAMException':'java.lang.RuntimeException';
        rejectGetter((kind<<16)|(key.charCodeAt(1)<<8)|key.charCodeAt(0),name,message);
    }
    const number=(key,kind,min,max)=>{
        const a=tag(key);
        if(!a)return null;
        const id=a[0],v=a[1];
        if(typeof v!=='number')rejectInteger(kind,id,kind===3?
            'Unexpected attribute value data type class '+a[2]+' for tag '+id:
            'Value for tag '+id+' is not Number: class '+a[2]);
        const value=a[4]===null?v:Number(a[4]);
        if(value<min||value>max) {
            const text=a[4]===null?String(v):a[4];
            // HTSJDK's byte getter also says Short in its diagnostic.
            rejectInteger(kind,id,kind===3?
                'Unsigned integer value of tag '+id+' is out of bounds for a 32-bit unsigned integer: '+text:
                'Value for tag '+id+' is not in '+(kind===2?'Integer':'Short')+' range: '+text);
        }
        return value;
    };
    let cigar,rawBlocks,blocks,samFlags;
    const blockData=()=>rawBlocks??(rawBlocks=samChecked(readArray('blocks')));
    const validation=samEnum(x.validation[0],x.validation[1]);
    function alignmentEnd(){
        if (!(flags&4)) readCigar();
        return samChecked(l.end);
    }
    function project(position,reverse,previous){
        if(position===0 || (reverse&&position<0))return 0;
        readCigar();
        let last=0;
        for(const b of blockData()){
            const start=b[reverse?1:0],other=b[reverse?0:1],end=(start+b[2]-1)|0;
            if(position<=end)return position<start?(previous?last:0):(other+position-start)|0;
            last=(other+b[2]-1)|0;
        }
        return 0;
    }
    const record={
        getHeader:()=>h,getReadName:()=>{observe(5);return checkedRead(r.name,11);},getReadNameLength:nameLength,
        getPairedReadName:()=>{observe(5);checkedRead(r.name,11);return r.pairedName;},
        getReadLength:()=>{observe(6);return r.length;},getReadBases:()=>{observe(7);checkedRead(r.basesError,12);return bases===undefined?(bases=readArray(false)):bases;},
        getReadString:readString,getBaseQualities:()=>{observe(8);checkedRead(r.qualitiesError,13);return qualities===undefined?(qualities=readArray(true)):qualities;},
        getBaseQualityString:qualityString,getOriginalBaseQualities:originalQualities,
        getReferenceName:()=>l.name,getReferenceIndex:()=>samChecked(l.index),getContig:()=>l.contig,
        getMateReferenceName:()=>l.mateName,getMateReferenceIndex:()=>samChecked(l.mateIndex),
        getMateAlignmentStart:()=>l.mateStart,getInferredInsertSize:()=>l.insert,
        getAlignmentStart:()=>l.start,getStart:()=>l.start,getAlignmentEnd:alignmentEnd,getEnd:alignmentEnd,
        getUnclippedStart:()=>{readCigar();return samChecked(l.left);},
        getUnclippedEnd:()=>{readCigar();return samChecked(l.right);},
        getMappingQuality:()=>x.quality,getFlags:()=>flags,
        getReadPairedFlag:()=>!!(flags&1),getProperPairFlag:()=>paired(2),getReadUnmappedFlag:()=>!!(flags&4),
        getMateUnmappedFlag:()=>paired(8),getReadNegativeStrandFlag:()=>!!(flags&16),
        getMateNegativeStrandFlag:()=>paired(32),getFirstOfPairFlag:()=>paired(64),getSecondOfPairFlag:()=>paired(128),
        isSecondaryAlignment:()=>!!(flags&256),getNotPrimaryAlignmentFlag:()=>!!(flags&256),
        getReadFailsVendorQualityCheckFlag:()=>!!(flags&512),getDuplicateReadFlag:()=>!!(flags&1024),
        getSupplementaryAlignmentFlag:()=>!!(flags&2048),isSecondaryOrSupplementary:()=>!!(flags&2304),
        getValidationStringency:()=>validation,
        getCigarString:()=>{readCigar(4);return samChecked(x.cigarText);},
        getCigarLength:()=>{readCigar(3);return samChecked(x.cigarLength);},
        getCigar:()=>{readCigar();return cigar===undefined?(cigar=samCigar(samChecked(readArray('cigar')))):cigar;},
        getAlignmentBlocks:()=>{readCigar();return blocks||(blocks=javaList(blockData().map(b=>samBean({
            getReadStart:()=>b[0],getReferenceStart:()=>b[1],getLength:()=>b[2]
        }))));},
        getReferencePositionAtReadPosition:pos=>project(pos,false,false),
        getReadPositionAtReferencePosition:(pos,previous)=>project(pos,true,previous),
        getSAMFlags:()=>samFlags||(samFlags=javaList(readArray('flags').map(f=>Object.assign(samEnum(f[0],f[1]),{
            intValue:()=>f[2],getLabel:()=>f[3],getDescription:()=>f[4],isSet:v=>!!(v&f[2]),isUnset:v=>!(v&f[2])
        })))),
        getReadGroup:()=>{const id=get('RG','java.lang.String');return h&&id!==null?h.getReadGroup(id):null;},
        getAttributes:()=>{readTags();return attributes();},getAttribute:k=>get(k),hasAttribute:k=>tag(k)!==null,
        getAttributesBinarySize:()=>deferred.accessed?x.attributesSize:x.lazy.initialSize,
        isUnsignedArrayAttribute:unsignedArray,
        getByteAttribute:k=>number(k,0,-128,127),getShortAttribute:k=>number(k,1,-32768,32767),
        getIntegerAttribute:k=>number(k,2,-2147483648,2147483647),getUnsignedIntegerAttribute:k=>number(k,3,0,4294967295),
        getStringAttribute:k=>get(k,'java.lang.String'),getCharacterAttribute:k=>get(k,'java.lang.Character'),
        getFloatAttribute:k=>get(k,'java.lang.Float'),getByteArrayAttribute:k=>get(k,'[B'),
        getSignedByteArrayAttribute:k=>get(k,'[B',false),getUnsignedByteArrayAttribute:k=>get(k,'[B',true),
        getSignedShortArrayAttribute:k=>get(k,'[S',false),getUnsignedShortArrayAttribute:k=>get(k,'[S',true),
        getSignedIntArrayAttribute:k=>get(k,'[I',false),getUnsignedIntArrayAttribute:k=>get(k,'[I',true),
        getFloatArrayAttribute:k=>get(k,'[F'),getSAMString:samText,toString:samText
    };
    if (!recordAliases) {
        const aliases=Object.create(null);
        aliases.length=0;
        samBean(record,aliases);
        recordAliases=aliases;
    } else {
        for (let i=0;i<recordAliases.length;i+=2) {
            const property=recordAliases[i+1];
            if (!(property in record)) Object.defineProperty(record,property,{get:record[recordAliases[i]]});
        }
    }
    return record;
}
"#;
