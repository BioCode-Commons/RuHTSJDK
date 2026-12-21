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

//! JavaScript predicates for variant records. The adapter exports read-only
//! projections. Each call refreshes the variant and retains the script realm.
//! Java host classes and record mutations are outside this native binding.
#![allow(non_snake_case)]
use super::{
    super::{
        Allele, Genotype, VariantAttribute as Attr, VariantAttributes, VariantContext,
        VariantContextError,
    },
    VariantContextFilter,
};
use crate::htsjdk::{
    samtools::{filter::AbstractJavascriptFilter, util::RuntimeScriptException as Error},
    variant::vcf::VCFHeader,
};
use boa_engine::{JsValue, NativeFunction};
use serde_json::{json, Value};
use std::sync::Arc;
use std::{io::Read, path::Path};

type Result<T> = std::result::Result<T, Error>;

pub struct JavascriptVariantFilter(AbstractJavascriptFilter);
impl JavascriptVariantFilter {
    pub const DEFAULT_HEADER_KEY: &'static str = "header";
    pub fn new(script: &str, header: &VCFHeader) -> Result<Self> {
        AbstractJavascriptFilter::new(script, header_data(header), "variant", ADAPTER).map(Self)
    }
    pub fn fromReader(reader: impl Read, header: &VCFHeader) -> Result<Self> {
        AbstractJavascriptFilter::fromReader(reader, header_data(header), "variant", ADAPTER)
            .map(Self)
    }
    pub fn fromFile(path: impl AsRef<Path>, header: &VCFHeader) -> Result<Self> {
        AbstractJavascriptFilter::fromFile(path, header_data(header), "variant", ADAPTER).map(Self)
    }
    pub fn getHeaderKey(&self) -> &'static str {
        Self::DEFAULT_HEADER_KEY
    }
    pub fn getRecordKey(&self) -> &'static str {
        "variant"
    }
    pub fn tryTest(&self, record: &VariantContext) -> Result<bool> {
        self.0.accept_with_samples(
            record_data(record),
            record_reader(record),
            recover_sample_error,
        )
    }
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

fn header_data(h: &VCFHeader) -> Value {
    json!({
        "contigs":h.getContigLines().into_iter().map(|c|json!([c.getID(),c.getContigIndex()])).collect::<Vec<_>>(),
        "samples":h.getGenotypeSamples(),"columns":h.getColumnCount(),"sorted":h.samplesWereAlreadySorted(),
        "infos":h.getInfoHeaderLines().into_iter().map(|x|x.getID()).collect::<Vec<_>>(),
        "formats":h.getFormatHeaderLines().into_iter().map(|x|x.getID()).collect::<Vec<_>>(),
        "filters":h.getFilterLines().into_iter().map(|x|x.getID()).collect::<Vec<_>>()
    })
}
fn allele(a: &Allele) -> Value {
    json!({"bases":a.getBaseString(),"display":a.getDisplayString(),"bytes":a.getBases(),
        "ref":a.isReference(),"called":a.isCalled(),"symbolic":a.isSymbolic(),"length":a.length(),
        "nonRef":a.isNonRefAllele(),"text":a.to_string()})
}
fn attribute(a: &Attr) -> Value {
    match a {
        Attr::Null => Value::Null,
        Attr::Missing => json!("."),
        Attr::String(v) => json!(v),
        Attr::Integer(v) => json!(v),
        Attr::Long(v) => json!(v),
        Attr::Float(v) => json!(v),
        Attr::Double(v) => json!(v),
        Attr::Boolean(v) => json!(v),
        Attr::Character(v) => json!(v),
        Attr::Allele(v) => json!(v.getBaseString()),
        Attr::Likelihoods(v) => json!(v.getAsString().ok()),
        Attr::List(v) => v.iter().map(attribute).collect(),
        Attr::Alleles(v) => v.iter().map(|a| json!(a.getBaseString())).collect(),
        Attr::Integers(v) => json!(v),
        Attr::Doubles(v) => json!(v),
    }
}
fn attributes(a: &VariantAttributes) -> Value {
    a.iter().map(|(k, v)| (k.clone(), attribute(v))).collect()
}
fn genotype(g: &Genotype) -> Value {
    json!({"sample":g.getSampleName(),"type":g.getType().name(),"dp":g.getDP(),"gq":g.getGQ(),
        "ad":g.getAD(),"pl":g.getPL(),"filters":g.getFilters(),"phase":g.isPhased(),
        "alleles":g.getAlleles().iter().map(allele).collect::<Vec<_>>(),
        "text":g.getGenotypeString(),"display":g.getGenotypeStringWithReferenceState(false),
        "attrs":attributes(&g.getExtendedAttributes()),"hetNonRef":g.isHetNonRef()})
}
// A script may retain a variant or a bound getter across calls. Keep that
// record's native data alive without rooting the realm. Each snapshot contains
// only owned Rust values, no Boa garbage-collected values.
#[derive(boa_gc::Trace, boa_gc::Finalize)]
struct RecordData {
    #[unsafe_ignore_trace]
    samples: Option<Arc<super::super::GenotypesContext>>,
    #[unsafe_ignore_trace]
    alleles: Vec<Allele>,
    #[unsafe_ignore_trace]
    attributes: Value,
}

// Keep the typed error on the thrown object, including when a script saves
// it for a later call. VariantContextError contains only owned strings.
#[derive(boa_gc::Trace, boa_gc::Finalize)]
struct SampleFailure(#[unsafe_ignore_trace] VariantContextError);
impl boa_engine::object::JsData for SampleFailure {}
fn recover_sample_error(value: &JsValue) -> Option<Error> {
    let object = value.as_object()?;
    let failure = object.downcast_ref::<SampleFailure>()?;
    Some(Error::withCause(failure.0.clone()))
}
fn sample_error(
    e: VariantContextError,
    context: &mut boa_engine::Context,
) -> boa_engine::JsResult<JsValue> {
    let object = boa_engine::JsObject::from_proto_and_data(None, SampleFailure(e.clone()));
    object.set(
        boa_engine::js_string!("name"),
        boa_engine::JsString::from(e.className()),
        true,
        context,
    )?;
    object.set(
        boa_engine::js_string!("message"),
        boa_engine::JsString::from(e.to_string()),
        true,
        context,
    )?;
    Err(boa_engine::JsError::from_opaque(object.into()))
}
fn record_reader(v: &VariantContext) -> NativeFunction {
    NativeFunction::from_copy_closure_with_captures(
        |_, args, data, context| {
            // Only the adapter passes a second argument. Keep both reads
            // independent of lazy genotype decoding and sample-name lookup.
            if let Some(field) = args.get(1).and_then(JsValue::as_string) {
                if field == boa_engine::js_string!("alleles") {
                    let alleles = Value::Array(data.alleles.iter().map(allele).collect());
                    return JsValue::from_json(&alleles, context);
                }
                return JsValue::from_json(&data.attributes, context);
            }
            let rows = match data.samples.as_ref().map(|g| g.getGenotypes()).transpose() {
                Ok(rows) => rows.unwrap_or_default(),
                Err(e) => return sample_error(e.into(), context),
            };
            if let Some(key) = args.first().and_then(JsValue::as_string) {
                // Keep the first matching index, just like the adapter's indexOf.
                // An unpaired surrogate cannot match a Rust sample name.
                let index = key.to_std_string().ok().and_then(|name| {
                    rows.iter()
                        .position(|g| g.getSampleName() == Some(name.as_str()))
                });
                return Ok(JsValue::from(index.map_or(-1, |i| i as i32)));
            }
            let value = if let Some(index) = args.first().and_then(JsValue::as_number) {
                if index.fract() != 0.0 || index < 0.0 || index >= rows.len() as f64 {
                    return sample_error(
                        VariantContextError::bounds(index as i32, rows.len()),
                        context,
                    );
                }
                rows.get(index as usize)
                    .map_or(Value::Null, |g| genotype(g))
            } else {
                Value::Array(rows.iter().map(|g| json!(g.getSampleName())).collect())
            };
            JsValue::from_json(&value, context)
        },
        RecordData {
            samples: v.genotypes.clone(),
            alleles: v.getAlleles().to_vec(),
            attributes: attributes(v.getAttributes()),
        },
    )
}

// Keep the original JSON key order for scripts enumerating variant methods.
// Only one integer per record crosses the JS boundary for these boolean fields.
macro_rules! variant_flags {
    ($($name:ident),+ $(,)?) => {
        const _: () = assert!([$(stringify!($name)),+].len() <= u32::BITS as usize);

        // Generate own methods from the same list so names and bit positions
        // cannot drift apart. Scripts can retain individual bound methods.
        macro_rules! flag_methods {
            () => { concat!($(stringify!($name), ":flag(),",)+) };
        }
        fn flag_bits(v: &VariantContext) -> u32 {
            [$(v.$name()),+].into_iter().enumerate()
                .fold(0, |mask, (i, value)| mask | (u32::from(value) << i))
        }
    };
}
variant_flags!(
    emptyID,
    filtersWereApplied,
    hasGenotypes,
    hasID,
    hasLog10PError,
    hasSymbolicAlleles,
    isBiallelic,
    isComplexIndel,
    isFiltered,
    isFullyDecoded,
    isIndel,
    isMNP,
    isMixed,
    isNotFiltered,
    isPointEvent,
    isReferenceBlock,
    isSNP,
    isSimpleDeletion,
    isSimpleIndel,
    isSimpleInsertion,
    isStructuralIndel,
    isSymbolic,
    isSymbolicOrSV,
    isVariant,
);

fn record_data(v: &VariantContext) -> Value {
    let filters = v.getFiltersMaybeNull().map(|set| {
        let mut names: Vec<_> = set.iter().collect();
        names.sort_unstable();
        names
    });
    json!({"contig":v.getContig(),"start":v.getStart(),"end":v.getEnd(),"id":v.getID(),
        "source":v.getSource(),"type":v.getType().name(),"flags":flag_bits(v),"filters":filters,
        "qual":v.getPhredScaledQual(),"error":v.getLog10PError(),"alleleCount":v.getAlleles().len(),
        "count":v.getNSamples()})
}

const ADAPTER: &str = concat!(
    r#"
function enumValue(name) {
    return {name:()=>name,toString:()=>name,equals:x=>x!=null&&String(x)===name};
}
function wrapHeader(h) {
    const contigs=javaList(h.contigs.map(([id,index])=>({getID:()=>id,getContigIndex:()=>index})));
    const samples=javaList(h.samples);
    const obj={getContigLines:()=>contigs,getGenotypeSamples:()=>samples,
      getNGenotypeSamples:()=>samples.length,hasGenotypingData:()=>samples.length!==0,
      getColumnCount:()=>h.columns,samplesWereAlreadySorted:()=>h.sorted};
    for(const [kind,entries] of [['Info',h.infos],['Format',h.formats],['Filter',h.filters]]){
        const list=javaList(entries.map(id=>({getID:()=>id})));
        obj['get'+kind+'HeaderLines']=()=>list;
        obj['get'+kind+'HeaderLine']=k=>list.find(e=>e.getID()===k)??null;
        obj['has'+kind+'Line']=k=>entries.includes(k);
    }
    return obj;
}
function wrapAllele(a){
    return {getBaseString:()=>a.bases,getDisplayString:()=>a.display,getBases:()=>a.bytes.slice(),
      isReference:()=>a.ref,isNonReference:()=>!a.ref,isCalled:()=>a.called,isNoCall:()=>!a.called,
      isSymbolic:()=>a.symbolic,isNonRefAllele:()=>a.nonRef,length:()=>a.length,toString:()=>a.text,
      equals:b=>b!=null && typeof b.getDisplayString==='function' &&
        b.getDisplayString()===a.display && b.isReference()===a.ref};
}
function attrs(a,read){
    let keys, map;
    const data=()=>{
        if(a==null)a=read(undefined,'attributes');
        // Take the key snapshot before a script can change the returned map.
        if(!keys)keys=Object.keys(a);
        return a;
    };
    const has=k=>{if(!keys)data();return keys.includes(String(k));};
    const get=(k,d=null)=>has(k)?a[k]:d;
    const number=(v,integer)=>{
        if((integer && !/^[+-]?\d+$/.test(String(v))) || (typeof v==='string'&&!v.trim()))
            throw new TypeError('Invalid numeric attribute');
        const n=Number(v);
        if(integer && (n< -2147483648||n>2147483647))throw new RangeError('Invalid integer');
        if(Number.isNaN(n)&&v!=='NaN')throw new TypeError('Invalid numeric attribute');
        return n;
    };
    const list=k=>{const v=get(k);return javaList(v==null?[]:Array.isArray(v)?v:[v]);};
    return {hasAttribute:has,getAttribute:get,getAttributes:()=>map??(map=javaMap(data())),getAttributeAsList:list,
      getAttributeAsString:(k,d)=>get(k)==null?d:String(get(k)),
      getAttributeAsInt:(k,d)=>get(k)==null?d:number(get(k),true),
      getAttributeAsDouble:(k,d)=>get(k)==null?d:number(get(k),false),
      getAttributeAsBoolean:(k,d)=>get(k)==null?d:String(get(k)).toLowerCase()==='true',
      getAttributeAsIntList:(k,d)=>javaList(list(k).map(v=>v==null||v==='.'?d:number(v,true))),
      getAttributeAsDoubleList:(k,d)=>javaList(list(k).map(v=>v==null||v==='.'?d:number(v,false)))};
}
function wrapGenotype(g){
    if(g==null)return null;
    let alleles;
    const type=g.type;
    const list=()=>alleles??(alleles=javaList(g.alleles.map(wrapAllele)));
    const ext=attrs(g.attrs);
    return {getSampleName:()=>g.sample,getType:()=>enumValue(type),getDP:()=>g.dp,getGQ:()=>g.gq,
      getAD:()=>g.ad,getPL:()=>g.pl,getAllele:i=>list().get(i),getAlleles:list,getPloidy:()=>g.alleles.length,
      hasDP:()=>g.dp!==-1,hasGQ:()=>g.gq!==-1,hasPL:()=>g.pl!=null,hasAD:()=>g.ad!=null,
      getFilters:()=>g.filters,isFiltered:()=>g.filters!=null,isPhased:()=>g.phase,
      isHet:()=>type==='HET',isHetNonRef:()=>g.hetNonRef,isHomRef:()=>type==='HOM_REF',
      isHomVar:()=>type==='HOM_VAR',isHom:()=>type==='HOM_VAR'||type==='HOM_REF',
      isNoCall:()=>type==='NO_CALL',isCalled:()=>type!=='NO_CALL'&&type!=='UNAVAILABLE',
      isAvailable:()=>type!=='UNAVAILABLE',isMixed:()=>type==='MIXED',
      getGenotypeString:(ignore=true)=>ignore?g.text:g.display,
      getExtendedAttributes:ext.getAttributes,hasExtendedAttribute:ext.hasAttribute,
      getExtendedAttribute:ext.getAttribute};
}
function wrapRecord(v,header,read){
    // Most predicates use only scalar fields. Build collection wrappers once,
    // on first access, sharing each allele across the two views.
    let alleles, alt, filters;
    const all=()=>{
        if(!alleles){
            alleles=javaList(read(undefined,'alleles').map(wrapAllele));
            alt=javaList(alleles.slice(1));
        }
        return alleles;
    };
    const alternates=()=>{all();return alt;};
    const filterList=()=>filters??(filters=javaList(v.filters??[]));
    const cached=[];
    let names, genotypes;
    const samples=()=>names??(names=read());
    const at=i=>cached[i]??(cached[i]=wrapGenotype(read(i)));
    // VariantContext checks only the upper bound. A negative integer goes
    // through GenotypesContext, which decodes first and throws on bad indices.
    const lookup=k=>{
        if(typeof k==='number')return k>=v.count?null:at(k);
        const i=names===undefined && typeof k==='string' ? read(k) : samples().indexOf(k);
        return i<0?null:at(i);
    };
    const view=()=>{
        if(genotypes)return genotypes;
        // Preserve raw FORMAT text for size-only calls. Neither creating the
        // list nor asking its length needs sample names or genotype objects.
        const index=k=>typeof k==='string' && k!=='' && String(+k)===k && Number.isInteger(+k) && +k>=0 && +k<v.count;
        const a=javaList(new Proxy(new Array(v.count),{
            get:(target,k,receiver)=>index(k)?at(+k):Reflect.get(target,k,receiver),
            has:(target,k)=>index(k)||Reflect.has(target,k)
        }));
        a.get=k=>typeof k==='number'?at(k):lookup(k);
        genotypes=a;
        return a;
    };
    let bit=0;
    const flag=()=>{
        const mask=1<<bit++;
        return ()=>(v.flags & mask)!==0;
    };
    return {
        ...attrs(null,read),
        getContig:()=>v.contig,getStart:()=>v.start,getEnd:()=>v.end,getID:()=>v.id,
        getSource:()=>v.source,getType:()=>enumValue(v.type),getFilters:filterList,
        getFiltersMaybeNull:()=>v.filters==null?null:filterList(),
        getPhredScaledQual:()=>v.qual,getLog10PError:()=>v.error,
        getNAlleles:()=>v.alleleCount,getAlleles:all,getReference:()=>all()[0],
        getAlternateAlleles:alternates,getAlternateAllele:i=>alternates().get(i),
        getAlleleIndex:a=>all().findIndex(x=>x.equals(a)),hasAllele:a=>all().some(x=>x.equals(a)),
        getNSamples:()=>v.count,getGenotype:lookup,hasGenotype:k=>lookup(k)!=null,
        getGenotypes:view,
        getSampleNames:()=>javaList(samples().slice()),
        getSampleNamesOrderedByName:()=>javaList(samples().slice().sort()),
"#,
    flag_methods!(),
    r#"
    };
}
"#
);
