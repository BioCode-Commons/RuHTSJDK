//! VCFHeader and the header lines as a script sees them.

use super::{super::super::GenotypesContext, variant::Variant};
use crate::htsjdk::{
    samtools::filter::script::{
        collections::{
            enums, fixed_list, hash_order, list_of, live_list, map, Constant, Entries, JavaEnum,
            JavaSet,
        },
        host::{
            instance, lend, ClassBuilder, Exception, Instance, IntoScript, JavaClass, New,
            Omittable, Text,
        },
        Dictionary, Sequence,
    },
    variant::vcf::{
        VCFCompoundHeaderLine, VCFHeader, VCFHeaderLineCount, VCFHeaderLineError,
        VCFHeaderLineType, VCFHeaderVersion, VCFMetadataLine, VCFSimpleHeaderLine, HEADER_FIELDS,
    },
};
use boa_engine::{Context, JsData, JsObject, JsResult, JsString, JsValue};
use boa_gc::{Finalize, GcRefCell, Trace};
use std::rc::Rc;

impl From<VCFHeaderLineError> for Exception {
    fn from(error: VCFHeaderLineError) -> Self {
        Self::from_error(
            error.className(),
            Some(&error.getMessage()),
            super::super::super::VariantContextError::new(error.className(), error.getMessage()),
        )
    }
}

enums!(
    VCFHeaderLineType => "htsjdk.variant.vcf.VCFHeaderLineType",
    VCFHeaderLineCount => "htsjdk.variant.vcf.VCFHeaderLineCount",
    HEADER_FIELDS => "htsjdk.variant.vcf.VCFHeader$HEADER_FIELDS",
);
impl JavaEnum for VCFHeaderVersion {
    const CLASS: &'static str = "htsjdk.variant.vcf.VCFHeaderVersion";
    fn constant(self) -> &'static str {
        self.name()
    }
    fn position(self) -> i32 {
        self.ordinal()
    }
    fn describe(class: &mut ClassBuilder<'_, Constant<Self>>) {
        class
            .method("getVersionString", |v, ()| v.0.getVersionString())
            .method("getFormatString", |v, ()| v.0.getFormatString())
            .method(
                "isAtLeastAsRecentAs",
                |v, (other,): (Instance<Constant<Self>>,)| {
                    other
                        .required()
                        .map(|other| v.0.isAtLeastAsRecentAs(other.0))
                },
            );
    }
}

// --------------------------------------------------------------------- lines

/// The header line classes differ in their methods. The parameter selects the
/// class, and the line itself keeps the variant.
#[derive(Trace, Finalize, JsData)]
struct Line<const CLASS: usize>(#[unsafe_ignore_trace] VCFMetadataLine);

const PLAIN: usize = 0;
const SIMPLE: usize = 1;
const INFO: usize = 2;
const FORMAT: usize = 3;
const FILTER: usize = 4;
const CONTIG: usize = 5;
const ALT: usize = 6;
const SAMPLE: usize = 7;
const PEDIGREE: usize = 8;
const META: usize = 9;

fn line_object(line: &VCFMetadataLine, context: &mut Context) -> JsObject {
    let copy = line.clone();
    match line {
        VCFMetadataLine::Plain(_) => instance(Line::<PLAIN>(copy), context),
        VCFMetadataLine::Simple(_) => instance(Line::<SIMPLE>(copy), context),
        VCFMetadataLine::Info(_) => instance(Line::<INFO>(copy), context),
        VCFMetadataLine::Format(_) => instance(Line::<FORMAT>(copy), context),
        VCFMetadataLine::Filter(_) => instance(Line::<FILTER>(copy), context),
        VCFMetadataLine::Contig(_) => instance(Line::<CONTIG>(copy), context),
        VCFMetadataLine::Alt(_) => instance(Line::<ALT>(copy), context),
        VCFMetadataLine::Sample(_) => instance(Line::<SAMPLE>(copy), context),
        VCFMetadataLine::Pedigree(_) => instance(Line::<PEDIGREE>(copy), context),
        VCFMetadataLine::Meta(_) => instance(Line::<META>(copy), context),
    }
}

impl<const CLASS: usize> Line<CLASS> {
    fn compound(&self) -> Option<&VCFCompoundHeaderLine> {
        match &self.0 {
            VCFMetadataLine::Info(line) => Some(line),
            VCFMetadataLine::Format(line) => Some(line),
            _ => None,
        }
    }
    fn simple(&self) -> Option<&VCFSimpleHeaderLine> {
        Some(match &self.0 {
            VCFMetadataLine::Simple(line) => line,
            VCFMetadataLine::Filter(line) => line,
            VCFMetadataLine::Contig(line) => line,
            VCFMetadataLine::Alt(line) => line,
            VCFMetadataLine::Sample(line) => line,
            VCFMetadataLine::Pedigree(line) => line,
            VCFMetadataLine::Meta(line) => line,
            _ => return None,
        })
    }

    fn describe_compound(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("getDescription", |l, ()| {
                l.compound().map(|line| line.getDescription().to_owned())
            })
            .getter("getType", |l, context| {
                l.compound()
                    .map(|line| Constant(line.getType()))
                    .into_script(context)
            })
            .getter("getCountType", |l, context| {
                l.compound()
                    .map(|line| Constant(line.getCountType()))
                    .into_script(context)
            })
            .method("isFixedCount", |l, ()| {
                l.compound().map(VCFCompoundHeaderLine::isFixedCount)
            })
            .method("getSource", |l, ()| {
                l.compound()
                    .and_then(|line| line.getSource().map(str::to_owned))
            })
            .method("getVersion", |l, ()| {
                l.compound()
                    .and_then(|line| line.getVersion().map(str::to_owned))
            })
            .method("getCount", |l, (site,): (Omittable<Instance<Variant>>,)| {
                let Some(line) = l.compound() else {
                    return Ok(None);
                };
                match site.0 {
                    None => Ok(Some(line.getCount()?)),
                    Some(site) => count_for(line, &site).map(Some),
                }
            })
            .method(
                "equalsExcludingDescription",
                |l, (other,): (Instance<Self>,)| {
                    let other = other.required()?;
                    Ok::<_, Exception>(match (l.compound(), other.compound()) {
                        (Some(a), Some(b)) => a.equalsExcludingDescription(b),
                        _ => false,
                    })
                },
            )
            .method("sameLineTypeAndName", |l, (other,): (Instance<Self>,)| {
                let other = other.required()?;
                Ok::<_, Exception>(match (l.compound(), other.compound()) {
                    (Some(a), Some(b)) => a.sameLineTypeAndName(b),
                    _ => false,
                })
            })
            .unsupported(COMPOUND_MISSING);
    }

    fn describe_simple(class: &mut ClassBuilder<'_, Self>) {
        class.getter("getGenericFields", |l, context| {
            let fields = l.simple().map_or_else(Vec::new, |line| {
                line.getGenericFields()
                    .iter()
                    .map(|(key, value)| (key.to_owned(), value.map(str::to_owned)))
                    .collect()
            });
            map(Rc::new(Fields(fields)), context)
        });
    }
}

pub(in super::super) const COMPOUND_MISSING: &[&str] =
    &["setNumberToUnbounded", "setSource", "setVersion"];

fn count_for(line: &VCFCompoundHeaderLine, site: &Instance<Variant>) -> Result<i32, Exception> {
    let site = site.required()?;
    let record = site.context();
    let genotypes: &GenotypesContext = record.getGenotypes();
    line.getCountForGenotypes(record.getNAlleles(), genotypes)
        .map_err(|error| Exception::new("java.lang.RuntimeException", error.to_string()))
}

/// The fields of a structured line, in the order of the file.
struct Fields(Vec<(String, Option<String>)>);
impl Entries for Fields {
    fn keys(&self) -> Vec<String> {
        self.0.iter().map(|(key, _)| key.clone()).collect()
    }
    fn value(&self, key: &str, context: &mut Context) -> JsResult<Option<JsValue>> {
        self.0
            .iter()
            .find(|(known, _)| known == key)
            .map(|(_, value)| value.clone().into_script(context))
            .transpose()
    }
}

impl<const CLASS_ID: usize> JavaClass for Line<CLASS_ID> {
    const CLASS: &'static str = match CLASS_ID {
        SIMPLE => "htsjdk.variant.vcf.VCFSimpleHeaderLine",
        INFO => "htsjdk.variant.vcf.VCFInfoHeaderLine",
        FORMAT => "htsjdk.variant.vcf.VCFFormatHeaderLine",
        FILTER => "htsjdk.variant.vcf.VCFFilterHeaderLine",
        CONTIG => "htsjdk.variant.vcf.VCFContigHeaderLine",
        ALT => "htsjdk.variant.vcf.VCFAltHeaderLine",
        SAMPLE => "htsjdk.variant.vcf.VCFSampleHeaderLine",
        PEDIGREE => "htsjdk.variant.vcf.VCFPedigreeHeaderLine",
        META => "htsjdk.variant.vcf.VCFMetaHeaderLine",
        _ => "htsjdk.variant.vcf.VCFHeaderLine",
    };

    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .getter("getKey", |l, context| l.0.getKey().into_script(context))
            .getter("getValue", |l, context| l.0.getValue().into_script(context))
            .method("shouldBeAddedToDictionary", |l, ()| {
                l.0.shouldBeAddedToDictionary()
            })
            .scoped("compareTo", |l, (other,): (JsValue,), context| {
                if other.is_null_or_undefined() {
                    let error = Exception::without_message("java.lang.NullPointerException");
                    return Err(error.throw(context));
                }
                // Two contig lines compare by position, all others by text.
                if let (VCFMetadataLine::Contig(line), Some(object)) = (&l.0, other.as_object()) {
                    if let Some(other) = object.downcast_ref::<Self>() {
                        if let VCFMetadataLine::Contig(other) = &other.0 {
                            return Ok(line.compareTo(other).into());
                        }
                    }
                }
                let other = other.to_string(context)?.to_std_string_lossy();
                let text = l.0.toString();
                text.map(|text| {
                    crate::htsjdk::samtools::util::JavaComparable::javaCompareTo(
                        text.as_str(),
                        other.as_str(),
                    )
                })
                .into_script(context)
            });
        if CLASS_ID != PLAIN {
            class.getter("getID", |l, context| l.0.getID().into_script(context));
        }
        match CLASS_ID {
            PLAIN => {}
            INFO | FORMAT => Self::describe_compound(class),
            _ => Self::describe_simple(class),
        }
        if CLASS_ID == FILTER {
            class.method("getDescription", |l, ()| match &l.0 {
                VCFMetadataLine::Filter(line) => line.getDescription().map(str::to_owned),
                _ => None,
            });
        }
        if CLASS_ID == CONTIG {
            class
                .method("getContigIndex", |l, ()| match &l.0 {
                    VCFMetadataLine::Contig(line) => Some(line.getContigIndex()),
                    _ => None,
                })
                .method("getSAMSequenceRecord", |l, ()| match &l.0 {
                    VCFMetadataLine::Contig(line) => {
                        line.getSAMSequenceRecord().map(|r| Some(New(Sequence(r))))
                    }
                    _ => Ok(None),
                });
        }
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.0.toString()?))
    }
    fn same(&self, other: &Self) -> bool {
        self.0 == other.0
    }
    fn hash(&self) -> Option<i32> {
        Some(self.0.hashCode())
    }
}

// -------------------------------------------------------------------- header

/// The header of the filtered file.
#[derive(Trace, Finalize, JsData)]
pub(in super::super) struct Header {
    #[unsafe_ignore_trace]
    header: Rc<VCFHeader>,
    /// Lines that the script has asked for, with their objects.
    lines: GcRefCell<Vec<KnownLine>>,
}
#[derive(Trace, Finalize)]
struct KnownLine {
    #[unsafe_ignore_trace]
    line: VCFMetadataLine,
    object: JsObject,
}

pub(in super::super) const HEADER_MISSING: &[&str] = &[
    "addMetaDataLine",
    "getVCFRecordComparator",
    "setSequenceDictionary",
    "setVCFHeaderVersion",
    "setWriteCommandLine",
    "setWriteEngineHeaders",
];

impl Header {
    pub(in super::super) fn new(header: Rc<VCFHeader>) -> Self {
        Self {
            header,
            lines: GcRefCell::default(),
        }
    }
    pub(super) fn header(&self) -> &VCFHeader {
        &self.header
    }

    /// Two reads of one line return the same object.
    fn line(&self, line: &VCFMetadataLine, context: &mut Context) -> JsValue {
        let known = self
            .lines
            .borrow()
            .iter()
            .find(|known| known.line == *line)
            .map(|known| known.object.clone());
        known
            .unwrap_or_else(|| {
                let object = line_object(line, context);
                self.lines.borrow_mut().push(KnownLine {
                    line: line.clone(),
                    object: object.clone(),
                });
                object
            })
            .into()
    }
    fn optional(&self, line: Option<VCFMetadataLine>, context: &mut Context) -> JsValue {
        line.map_or(JsValue::null(), |line| self.line(&line, context))
    }
    fn objects(
        &self,
        lines: impl IntoIterator<Item = VCFMetadataLine>,
        context: &mut Context,
    ) -> Vec<JsValue> {
        lines
            .into_iter()
            .map(|line| line_object(&line, context).into())
            .collect()
    }
}

struct Offsets(Rc<VCFHeader>);
impl Entries for Offsets {
    fn keys(&self) -> Vec<String> {
        let names = self.0.getSampleNamesInOrder().unwrap_or_default();
        let keys: Vec<_> = names.iter().map(|name| Some(name.as_str())).collect();
        hash_order(&keys, keys.len())
            .into_iter()
            .map(|index| names[index].clone())
            .collect()
    }
    fn fixed(&self) -> bool {
        false
    }
    fn value(&self, key: &str, _context: &mut Context) -> JsResult<Option<JsValue>> {
        Ok(self
            .0
            .getSampleNameToOffset()
            .and_then(|offsets| offsets.get(key))
            .map(|offset| JsValue::from(*offset)))
    }
}

impl JavaClass for Header {
    const CLASS: &'static str = "htsjdk.variant.vcf.VCFHeader";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("getNGenotypeSamples", |h, ()| {
                h.header.getNGenotypeSamples()
            })
            .method("hasGenotypingData", |h, ()| h.header.hasGenotypingData())
            .method("samplesWereAlreadySorted", |h, ()| {
                h.header.samplesWereAlreadySorted()
            })
            .method("getColumnCount", |h, ()| h.header.getColumnCount())
            .method("isWriteEngineHeaders", |h, ()| {
                h.header.isWriteEngineHeaders()
            })
            .method("isWriteCommandLine", |h, ()| h.header.isWriteCommandLine())
            .getter("getVCFHeaderVersion", |h, context| {
                h.header
                    .getVCFHeaderVersion()
                    .map(Constant)
                    .into_script(context)
            })
            .getter("getHeaderFields", |h, context| {
                JavaSet::changeable(h.header.getHeaderFields().map(Constant), context)
            })
            .getter("getGenotypeSamples", |h, context| {
                let names = h.header.getGenotypeSamples();
                let names = names
                    .iter()
                    .map(|name| JsString::from(name.as_str()).into());
                let names = live_list(names.collect(), context);
                lend(names, "getGenotypeSamples", context)
            })
            .getter("getSampleNamesInOrder", |h, context| {
                match h.header.getSampleNamesInOrder() {
                    Some(names) => {
                        let names = names
                            .iter()
                            .map(|name| JsString::from(name.as_str()).into());
                        let names = live_list(names.collect(), context);
                        lend(names, "getSampleNamesInOrder", context)
                    }
                    None => Ok(JsValue::null()),
                }
            })
            .getter("getSampleNameToOffset", |h, context| {
                if h.header.getSampleNameToOffset().is_none() {
                    return Ok(JsValue::null());
                }
                map(Rc::new(Offsets(Rc::clone(&h.header))), context)
            })
            .getter("getSequenceDictionary", |h, context| {
                h.header
                    .getSequenceDictionary()
                    .map(|dictionary| dictionary.map(|d| New(Dictionary::new(d))))
                    .into_script(context)
            })
            .getter("getContigLines", |h, context| {
                let lines = h
                    .header
                    .getContigLines()
                    .into_iter()
                    .cloned()
                    .map(Into::into);
                let lines = h.objects(lines, context);
                lend(fixed_list(lines, context), "getContigLines", context)
            })
            .getter("getFilterLines", |h, context| {
                let lines = h
                    .header
                    .getFilterLines()
                    .into_iter()
                    .cloned()
                    .map(Into::into);
                list_of(h.objects(lines, context), context)
            })
            .getter("getIDHeaderLines", |h, context| {
                let lines = h
                    .header
                    .getMetaDataInInputOrder()
                    .into_iter()
                    .filter(|line| line.asIDHeaderLine().is_some());
                list_of(h.objects(lines, context), context)
            })
            .getter("getMetaDataInInputOrder", |h, context| {
                let lines = h.header.getMetaDataInInputOrder();
                JavaSet::of(h.objects(lines, context), context)
            })
            .getter("getMetaDataInSortedOrder", |h, context| {
                match h.header.getMetaDataInSortedOrder() {
                    Ok(lines) => JavaSet::of(h.objects(lines, context), context),
                    Err(error) => Err(Exception::from(error).throw(context)),
                }
            })
            .getter("getInfoHeaderLines", |h, context| {
                let lines = h.header.getInfoHeaderLines().into_iter().cloned();
                JavaSet::changeable(h.objects(lines.map(Into::into), context), context)
            })
            .getter("getFormatHeaderLines", |h, context| {
                let lines = h.header.getFormatHeaderLines().into_iter().cloned();
                JavaSet::changeable(h.objects(lines.map(Into::into), context), context)
            })
            .getter("getOtherHeaderLines", |h, context| {
                let lines = h.header.getOtherHeaderLines().into_iter().cloned();
                JavaSet::changeable(h.objects(lines, context), context)
            })
            .scoped("getMetaDataLine", |h, (key,): (Text,), context| {
                let line = h.header.getMetaDataLine(&key.0.unwrap_or_default());
                Ok(h.optional(line.cloned(), context))
            })
            .scoped("getOtherHeaderLine", |h, (key,): (Text,), context| {
                let line = h.header.getOtherHeaderLine(&key.0.unwrap_or_default());
                Ok(h.optional(line.cloned(), context))
            })
            .scoped("getInfoHeaderLine", |h, (id,): (Text,), context| {
                let line = h.header.getInfoHeaderLine(&id.0.unwrap_or_default());
                Ok(h.optional(line.cloned().map(Into::into), context))
            })
            .scoped("getFormatHeaderLine", |h, (id,): (Text,), context| {
                let line = h.header.getFormatHeaderLine(&id.0.unwrap_or_default());
                Ok(h.optional(line.cloned().map(Into::into), context))
            })
            .scoped("getFilterHeaderLine", |h, (id,): (Text,), context| {
                let line = h.header.getFilterHeaderLine(&id.0.unwrap_or_default());
                Ok(h.optional(line.cloned().map(Into::into), context))
            })
            .method("hasInfoLine", |h, (id,): (Text,)| {
                h.header.hasInfoLine(&id.0.unwrap_or_default())
            })
            .method("hasFormatLine", |h, (id,): (Text,)| {
                h.header.hasFormatLine(&id.0.unwrap_or_default())
            })
            .method("hasFilterLine", |h, (id,): (Text,)| {
                h.header.hasFilterLine(&id.0.unwrap_or_default())
            })
            .unsupported(HEADER_MISSING);
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.header.toString()?))
    }
}
