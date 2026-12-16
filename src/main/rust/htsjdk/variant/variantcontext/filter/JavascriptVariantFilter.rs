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
use serde_json::{json, Value};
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
        self.0.accept(record_data(record))
    }
}
impl VariantContextFilter for JavascriptVariantFilter {
    fn test(&self, record: &VariantContext) -> std::result::Result<bool, VariantContextError> {
        self.tryTest(record)
            .map_err(|e| VariantContextError::new("java.lang.RuntimeException", e.to_string()))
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
fn record_data(v: &VariantContext) -> Value {
    let mut filters: Vec<_> = v.getFilters().iter().collect();
    filters.sort_unstable();
    let mut flags = serde_json::Map::new();
    macro_rules! flags{($($name:ident),*)=>{$(flags.insert(stringify!($name).to_owned(),json!(v.$name()));)*};}
    flags!(
        hasID,
        emptyID,
        isFullyDecoded,
        isBiallelic,
        isSNP,
        isVariant,
        isPointEvent,
        isIndel,
        isSimpleInsertion,
        isSimpleDeletion,
        isSimpleIndel,
        isComplexIndel,
        isSymbolic,
        isStructuralIndel,
        isSymbolicOrSV,
        isMNP,
        isMixed,
        isReferenceBlock,
        hasSymbolicAlleles,
        filtersWereApplied,
        isFiltered,
        isNotFiltered,
        hasLog10PError,
        hasGenotypes
    );
    let mut rows = Vec::new();
    let mut failure = None;
    for i in 0..v.getNSamples() {
        match v.getGenotypeByIndex(i) {
            Ok(Some(g)) => rows.push(genotype(g)),
            Ok(None) => rows.push(Value::Null),
            Err(e) => {
                failure = Some(e.to_string());
                break;
            }
        }
    }
    json!({"contig":v.getContig(),"start":v.getStart(),"end":v.getEnd(),"id":v.getID(),
        "source":v.getSource(),"type":v.getType().name(),"flags":flags,"filters":filters,
        "qual":v.getPhredScaledQual(),"error":v.getLog10PError(),"attrs":attributes(v.getAttributes()),
        "alleles":v.getAlleles().iter().map(allele).collect::<Vec<_>>(),
        "count":v.getNSamples(),"samples":rows,"failure":failure})
}

const ADAPTER: &str = r#"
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
function attrs(a){
    const keys=Object.keys(a);
    const map=javaMap(a);
    const has=k=>keys.includes(String(k));
    const get=(k,d=null)=>has(k)?map[k]:d;
    const number=(v,integer)=>{
        if((integer && !/^[+-]?\d+$/.test(String(v))) || (typeof v==='string'&&!v.trim()))
            throw new TypeError('Invalid numeric attribute');
        const n=Number(v);
        if(integer && (n< -2147483648||n>2147483647))throw new RangeError('Invalid integer');
        if(Number.isNaN(n)&&v!=='NaN')throw new TypeError('Invalid numeric attribute');
        return n;
    };
    const list=k=>{const v=get(k);return javaList(v==null?[]:Array.isArray(v)?v:[v]);};
    return {hasAttribute:has,getAttribute:get,getAttributes:()=>map,getAttributeAsList:list,
      getAttributeAsString:(k,d)=>get(k)==null?d:String(get(k)),
      getAttributeAsInt:(k,d)=>get(k)==null?d:number(get(k),true),
      getAttributeAsDouble:(k,d)=>get(k)==null?d:number(get(k),false),
      getAttributeAsBoolean:(k,d)=>get(k)==null?d:String(get(k)).toLowerCase()==='true',
      getAttributeAsIntList:(k,d)=>javaList(list(k).map(v=>v==null||v==='.'?d:number(v,true))),
      getAttributeAsDoubleList:(k,d)=>javaList(list(k).map(v=>v==null||v==='.'?d:number(v,false)))};
}
function wrapGenotype(g){
    if(g==null)return null;
    const a=javaList(g.alleles.map(wrapAllele)),type=g.type;
    const ext=attrs(g.attrs);
    return {getSampleName:()=>g.sample,getType:()=>enumValue(type),getDP:()=>g.dp,getGQ:()=>g.gq,
      getAD:()=>g.ad,getPL:()=>g.pl,getAllele:i=>a.get(i),getAlleles:()=>a,getPloidy:()=>a.length,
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
function wrapRecord(v,header){
    const alleles=javaList(v.alleles.map(wrapAllele)),alt=javaList(alleles.slice(1));
    const filters=javaList(v.filters);
    const cached=[];
    const lookup=k=>{
        if(v.failure!==null)throw new Error(v.failure);
        const i=typeof k==='number'?k:v.samples.findIndex(x=>x&&x.sample===k);
        if(i<0||i>=v.count)return null;
        if(!cached[i])cached[i]=wrapGenotype(v.samples[i]);
        return cached[i];
    };
    const result=Object.assign(attrs(v.attrs),{
        getContig:()=>v.contig,getStart:()=>v.start,getEnd:()=>v.end,getID:()=>v.id,
        getSource:()=>v.source,getType:()=>enumValue(v.type),getFilters:()=>filters,
        getFiltersMaybeNull:()=>v.flags.filtersWereApplied?filters:null,
        getPhredScaledQual:()=>v.qual,getLog10PError:()=>v.error,
        getNAlleles:()=>alleles.length,getAlleles:()=>alleles,getReference:()=>alleles[0],
        getAlternateAlleles:()=>alt,getAlternateAllele:i=>alt.get(i),
        getAlleleIndex:a=>alleles.findIndex(x=>x.equals(a)),hasAllele:a=>alleles.some(x=>x.equals(a)),
        getNSamples:()=>v.count,getGenotype:lookup,hasGenotype:k=>lookup(k)!=null,
        getGenotypes:()=>javaList(v.samples.map((_,i)=>lookup(i))),
        getSampleNames:()=>javaList(v.samples.map(g=>g.sample)),
        getSampleNamesOrderedByName:()=>javaList(v.samples.map(g=>g.sample).sort())
    });
    for(const key of Object.keys(v.flags))result[key]=()=>v.flags[key];
    return result;
}
"#;
