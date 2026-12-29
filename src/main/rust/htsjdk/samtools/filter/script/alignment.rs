//! SAMFileHeader and its records as a script sees them.

use super::{
    collections::{enums, fixed_list, list_of, Constant, JavaEnum},
    dictionary::{
        header_attributes, text_getters, NameOrIndex, DICTIONARY_MISSING, SEQUENCE_MISSING,
    },
    host::{instance, lend, ClassBuilder, Exception, Instance, IntoScript, JavaClass, New, Text},
    Dictionary, Missing,
};
use crate::htsjdk::samtools::{
    util::Iso8601Date, GroupOrder, SAMFileHeader, SAMProgramRecord, SAMReadGroupRecord,
    SAMValidationError, SAMValidationErrorType, SortOrder,
};
use boa_engine::{Context, JsData, JsObject, JsResult, JsString, JsValue};
use boa_gc::{Finalize, GcRefCell, Trace};
use std::sync::Arc;

/// Methods that a script can't use, for the check before the first record.
pub(crate) const MISSING: &[Missing] = &[
    ("SAMFileHeader", HEADER_MISSING),
    ("SAMSequenceDictionary", DICTIONARY_MISSING),
    ("SAMSequenceRecord", SEQUENCE_MISSING),
    ("SAMReadGroupRecord", READ_GROUP_MISSING),
    ("SAMProgramRecord", PROGRAM_MISSING),
    ("SAMFileHeader.SortOrder", SORT_ORDER_MISSING),
    ("SAMValidationError", PROBLEM_MISSING),
];
enums!(
    GroupOrder => "htsjdk.samtools.SAMFileHeader$GroupOrder",
    SAMValidationErrorType => "htsjdk.samtools.SAMValidationError$Type",
);

impl JavaEnum for SortOrder {
    const CLASS: &'static str = "htsjdk.samtools.SAMFileHeader$SortOrder";
    fn constant(self) -> &'static str {
        self.name()
    }
    fn position(self) -> i32 {
        self.ordinal()
    }
    fn describe(class: &mut ClassBuilder<'_, Constant<Self>>) {
        class.unsupported(SORT_ORDER_MISSING);
    }
}
const SORT_ORDER_MISSING: &[&str] = &["getComparator", "getComparatorInstance"];

/// The header, and the objects that every access to it shares.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct Header {
    #[unsafe_ignore_trace]
    pub(super) header: Arc<SAMFileHeader>,
    dictionary: GcRefCell<Option<JsObject>>,
    groups: GcRefCell<Option<JsObject>>,
    programs: GcRefCell<Option<JsObject>>,
}
impl Header {
    fn new(header: Arc<SAMFileHeader>) -> Self {
        Self {
            header,
            dictionary: GcRefCell::default(),
            groups: GcRefCell::default(),
            programs: GcRefCell::default(),
        }
    }
    /// Read a part of the header on the first access.
    fn shared(
        cell: &GcRefCell<Option<JsObject>>,
        context: &mut Context,
        make: impl FnOnce(&mut Context) -> JsObject,
    ) -> JsObject {
        if let Some(known) = &*cell.borrow() {
            return known.clone();
        }
        let object = make(context);
        *cell.borrow_mut() = Some(object.clone());
        object
    }
    fn dictionary(&self, context: &mut Context) -> JsObject {
        Self::shared(&self.dictionary, context, |context| {
            let dictionary = self.header.getSequenceDictionary().clone();
            instance(Dictionary::new(dictionary), context)
        })
    }
    fn groups(&self, context: &mut Context) -> JsObject {
        Self::shared(&self.groups, context, |context| {
            let groups = self
                .header
                .getReadGroups()
                .iter()
                .map(|group| instance(ReadGroup(group.clone()), context).into())
                .collect();
            fixed_list(groups, context)
        })
    }
    fn programs(&self, context: &mut Context) -> JsObject {
        Self::shared(&self.programs, context, |context| {
            let programs = self
                .header
                .getProgramRecords()
                .iter()
                .map(|program| instance(Program(program.clone()), context).into())
                .collect();
            fixed_list(programs, context)
        })
    }
    pub(super) fn group(&self, id: Option<&str>, context: &mut Context) -> JsResult<JsValue> {
        let position = self
            .header
            .getReadGroups()
            .iter()
            .position(|group| group.getId() == id);
        match position {
            Some(index) => self.groups(context).get(index as u32, context),
            None => Ok(JsValue::null()),
        }
    }
    fn with_dictionary(
        &self,
        context: &mut Context,
        read: impl FnOnce(&Dictionary, &mut Context) -> JsValue,
    ) -> JsValue {
        let object = self.dictionary(context);
        let dictionary = object.downcast_ref::<Dictionary>();
        dictionary.map_or(JsValue::null(), |dictionary| read(&dictionary, context))
    }
}

const HEADER_MISSING: &[&str] = &[
    "addComment",
    "addProgramRecord",
    "addReadGroup",
    "addSequence",
    "addValidationError",
    "createProgramRecord",
    "setComments",
    "setGroupOrder",
    "setProgramRecords",
    "setReadGroups",
    "setSequenceDictionary",
    "setSortOrder",
    "setTextHeader",
    "setValidationErrors",
];

impl JavaClass for Header {
    const CLASS: &'static str = "htsjdk.samtools.SAMFileHeader";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        text_getters!(class, header, getVersion, getCreator, getSAMString,);
        class
            .method("getTextHeader", |_, ()| ())
            .getter("getSortOrder", |h, context| {
                Constant(h.header.getSortOrder()).into_script(context)
            })
            .getter("getGroupOrder", |h, context| {
                Constant(h.header.getGroupOrder()).into_script(context)
            })
            .getter("getAttributes", |h, context| {
                header_attributes(h.header.getAttributes(), context)
            })
            .method("getAttribute", |h, (key,): (Text,)| {
                key.as_deref()
                    .and_then(|key| h.header.getAttribute(key))
                    .map(str::to_owned)
            })
            .getter("getComments", |h, context| {
                let comments = h
                    .header
                    .getComments()
                    .iter()
                    .map(|text| JsString::from(text.as_str()).into())
                    .collect();
                lend(fixed_list(comments, context), "getComments", context)
            })
            .getter("getSequenceDictionary", |h, context| {
                Ok(h.dictionary(context).into())
            })
            .scoped("getSequence", |h, (key,): (NameOrIndex,), context| {
                Ok(h.with_dictionary(context, |d, context| d.sequence(&key, context)))
            })
            .scoped("getSequenceIndex", |h, (name,): (Text,), context| {
                Ok(h.with_dictionary(context, |d, _| d.index_of(&name).into()))
            })
            .getter("getReadGroups", |h, context| {
                lend(h.groups(context), "getReadGroups", context)
            })
            .scoped("getReadGroup", |h, (id,): (Text,), context| {
                h.group(id.as_deref(), context)
            })
            .getter("getProgramRecords", |h, context| {
                lend(h.programs(context), "getProgramRecords", context)
            })
            .scoped("getProgramRecord", |h, (id,): (Text,), context| {
                let position = h
                    .header
                    .getProgramRecords()
                    .iter()
                    .position(|program| program.getId() == id.as_deref());
                match position {
                    Some(index) => h.programs(context).get(index as u32, context),
                    None => Ok(JsValue::null()),
                }
            })
            .getter("getValidationErrors", |h, context| {
                let errors = h.header.getValidationErrors().to_vec();
                list_of(errors.into_iter().map(|e| New(Problem(e))), context)
            })
            .method("getId", |_, ()| {
                Err::<(), _>(Exception::new(
                    "java.lang.UnsupportedOperationException",
                    format!("Method not implemented for: class {}", Self::CLASS),
                ))
            })
            .method("clone", |h, ()| {
                h.header
                    .tryClone()
                    .map(|copy| New(Self::new(Arc::new(copy))))
                    .map_err(|error| Exception::argument(error.to_string()))
            })
            .unsupported(HEADER_MISSING)
            .unsupported(&["setAttribute"]);
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.header.toString()))
    }
    fn same(&self, other: &Self) -> bool {
        self.header.equals(&other.header)
    }
    fn hash(&self) -> Option<i32> {
        self.header.hashCode().ok()
    }
}

/// The headers that records have named so far. A record of the filtered file
/// returns the same object as the global variable.
struct KnownHeaders(Vec<(Arc<SAMFileHeader>, JsObject)>);

/// The object for a header. The first call defines the global variable.
pub(crate) fn header_object(header: &Arc<SAMFileHeader>, context: &mut Context) -> JsObject {
    let mut known = context
        .remove_data::<KnownHeaders>()
        .map_or_else(Vec::new, |known| known.0);
    let found = known
        .iter()
        .find(|(other, _)| Arc::ptr_eq(other, header))
        .or_else(|| known.first().filter(|(first, _)| first.equals(header)))
        .map(|(_, object)| object.clone());
    let object = found.unwrap_or_else(|| instance(Header::new(Arc::clone(header)), context));
    if !known.iter().any(|(other, _)| Arc::ptr_eq(other, header)) {
        // Keep the filter's own header and the one of the latest records.
        known.truncate(1);
        known.push((Arc::clone(header), object.clone()));
    }
    context.insert_data(KnownHeaders(known));
    object
}

#[derive(Trace, Finalize, JsData)]
struct ReadGroup(#[unsafe_ignore_trace] SAMReadGroupRecord);

const READ_GROUP_MISSING: &[&str] = &[
    "setBarcodes",
    "setFlowOrder",
    "setKeySequence",
    "setLibrary",
    "setPlatform",
    "setPlatformModel",
    "setPlatformUnit",
    "setPredictedMedianInsertSize",
    "setProgramGroup",
    "setRunDate",
    "setSample",
    "setSequencingCenter",
];

/// The methods that every header record with an ID has.
macro_rules! header_record {
    ($class:ident) => {
        $class
            .getter("getAttributes", |r, context| {
                header_attributes(r.0.getAttributes(), context)
            })
            .method("getAttribute", |r, (key,): (Text,)| {
                key.as_deref()
                    .and_then(|key| r.0.getAttribute(key))
                    .map(str::to_owned)
            })
            .method("equivalent", |r, (other,): (Instance<Self>,)| {
                other.required().map(|other| r.0.equivalent(&other.0))
            })
            .unsupported(&["setAttribute"])
    };
}

impl JavaClass for ReadGroup {
    const CLASS: &'static str = "htsjdk.samtools.SAMReadGroupRecord";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        text_getters!(
            class,
            0,
            getId,
            getReadGroupId,
            getSample,
            getLibrary,
            getPlatformUnit,
            getPlatform,
            getFlowOrder,
            getKeySequence,
            getSequencingCenter,
            getDescription,
            getProgramGroup,
            getPlatformModel,
            getSAMString,
        );
        class
            .getter("getBarcodes", |g, context| match g.0.getBarcodes() {
                Some(barcodes) => list_of(barcodes, context),
                None => Ok(JsValue::null()),
            })
            .method("getRunDate", |g, ()| {
                g.0.getRunDate()
                    .map(|date| date.map(|date| New(RunDate(date))))
                    .map_err(|error| {
                        Exception::new(
                            "htsjdk.samtools.util.DateParser$InvalidDateException",
                            error.to_string(),
                        )
                    })
            })
            .method("getPredictedMedianInsertSize", |g, ()| {
                g.0.getPredictedMedianInsertSize()
                    .map_err(|message| Exception::new("java.lang.NumberFormatException", message))
            });
        header_record!(class).unsupported(READ_GROUP_MISSING);
        class.unsupported(&["setDescription"]);
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.0.to_string()))
    }
    fn same(&self, other: &Self) -> bool {
        self.0 == other.0
    }
    fn hash(&self) -> Option<i32> {
        self.0.hashCode().ok()
    }
}

#[derive(Trace, Finalize, JsData)]
struct Program(#[unsafe_ignore_trace] SAMProgramRecord);

const PROGRAM_MISSING: &[&str] = &[
    "setCommandLine",
    "setPreviousProgramGroupId",
    "setProgramName",
    "setProgramVersion",
];

impl JavaClass for Program {
    const CLASS: &'static str = "htsjdk.samtools.SAMProgramRecord";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        text_getters!(
            class,
            0,
            getId,
            getProgramGroupId,
            getProgramName,
            getProgramVersion,
            getCommandLine,
            getPreviousProgramGroupId,
            getSAMString,
        );
        header_record!(class).unsupported(PROGRAM_MISSING);
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.0.to_string()))
    }
    fn same(&self, other: &Self) -> bool {
        self.0 == other.0
    }
    fn hash(&self) -> Option<i32> {
        Some(self.0.hashCode())
    }
}

/// The DT attribute of a read group.
#[derive(Trace, Finalize, JsData)]
struct RunDate(#[unsafe_ignore_trace] Iso8601Date);
impl JavaClass for RunDate {
    const CLASS: &'static str = "htsjdk.samtools.util.Iso8601Date";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("getTime", |d, ()| d.0.getTime())
            .method("before", |d, (other,): (Instance<Self>,)| {
                other.required().map(|other| d.0.before(&other.0))
            })
            .method("after", |d, (other,): (Instance<Self>,)| {
                other.required().map(|other| d.0.after(&other.0))
            })
            .method("compareTo", |d, (other,): (Instance<Self>,)| {
                other.required().map(|other| d.0.compareTo(&other.0))
            })
            .unsupported(&[
                "getDate",
                "getDay",
                "getHours",
                "getMinutes",
                "getMonth",
                "getSeconds",
                "getTimezoneOffset",
                "getYear",
                "toInstant",
            ]);
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.0.toString()))
    }
    fn same(&self, other: &Self) -> bool {
        self.0.equals(&other.0)
    }
    fn hash(&self) -> Option<i32> {
        Some(self.0.hashCode())
    }
}

/// SAMValidationError.
#[derive(Trace, Finalize, JsData)]
struct Problem(#[unsafe_ignore_trace] SAMValidationError);
const PROBLEM_MISSING: &[&str] = &["setRecordNumber", "setSource"];

impl JavaClass for Problem {
    const CLASS: &'static str = "htsjdk.samtools.SAMValidationError";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        text_getters!(
            class,
            0,
            getMessage,
            getReadName,
            getRecordNumber,
            getSource,
        );
        class
            .getter("getType", |p, context| {
                Constant(p.0.getType()).into_script(context)
            })
            .unsupported(PROBLEM_MISSING);
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.0.toString()))
    }
}
pub(super) fn problems(
    errors: Option<Vec<SAMValidationError>>,
    context: &mut Context,
) -> JsResult<JsValue> {
    match errors {
        Some(errors) => list_of(errors.into_iter().map(|error| New(Problem(error))), context),
        None => Ok(JsValue::null()),
    }
}
