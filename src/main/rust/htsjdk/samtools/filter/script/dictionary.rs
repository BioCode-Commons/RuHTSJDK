//! SAMSequenceDictionary and SAMSequenceRecord as a script sees them.

use super::{
    collections::{fixed_list, JavaEntry, JavaSet},
    host::{
        instance, lend, Argument, ClassBuilder, Exception, Instance, IntoScript, JavaClass, Text,
    },
};
use crate::htsjdk::samtools::{SAMSequenceDictionary, SAMSequenceRecord};
use boa_engine::{Context, JsData, JsObject, JsResult, JsString, JsValue};
use boa_gc::{Finalize, GcRefCell, Trace};
use std::rc::Rc;

/// An argument of a method that takes either a name or a position.
pub(crate) enum NameOrIndex {
    Name(Option<String>),
    Index(i32),
}
impl Argument for NameOrIndex {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        if value.is_number() {
            return i32::read(value, context).map(Self::Index);
        }
        if value.is_undefined() || value.is_object() {
            return Err(ambiguous(context));
        }
        Text::read(value, context).map(|name| Self::Name(name.0))
    }
}

/// Nashorn can't choose between overloads for this argument.
pub(crate) fn ambiguous(context: &mut Context) -> boa_engine::JsError {
    Exception::new(
        "java.lang.RuntimeException",
        "java.lang.NoSuchMethodException: Can't unambiguously select between fixed arity signatures",
    )
    .throw(context)
}

/// The attributes of any header record, as a set of entries.
pub(crate) fn header_attributes(
    attributes: &[(String, String)],
    context: &mut Context,
) -> JsResult<JsValue> {
    let entries: Vec<_> = attributes
        .iter()
        .map(|(key, value)| {
            JavaEntry::new(
                JsString::from(key.as_str()).into(),
                JsString::from(value.as_str()).into(),
            )
        })
        .collect();
    JavaSet::changeable(entries, context)
}

#[derive(Trace, Finalize, JsData)]
pub(crate) struct Dictionary {
    #[unsafe_ignore_trace]
    dictionary: Rc<SAMSequenceDictionary>,
    /// Every sequence is one object, however the script reaches it.
    sequences: GcRefCell<Vec<Option<JsObject>>>,
}
impl Dictionary {
    pub(crate) fn new(dictionary: SAMSequenceDictionary) -> Self {
        let count = dictionary.getSequences().len();
        Self {
            dictionary: Rc::new(dictionary),
            sequences: GcRefCell::new(vec![None; count]),
        }
    }
    fn at(&self, index: usize, context: &mut Context) -> JsValue {
        if let Some(Some(known)) = self.sequences.borrow().get(index) {
            return known.clone().into();
        }
        let Some(record) = self.dictionary.getSequences().get(index) else {
            return JsValue::null();
        };
        let object = instance(Sequence(record.clone()), context);
        self.sequences.borrow_mut()[index] = Some(object.clone());
        object.into()
    }
    pub(crate) fn sequence(&self, key: &NameOrIndex, context: &mut Context) -> JsValue {
        let index = match key {
            NameOrIndex::Index(index) => usize::try_from(*index).ok(),
            NameOrIndex::Name(name) => {
                let index = self.dictionary.getSequenceIndex(name.as_deref());
                usize::try_from(index).ok()
            }
        };
        index.map_or(JsValue::null(), |index| self.at(index, context))
    }
    pub(crate) fn index_of(&self, name: &Text) -> i32 {
        self.dictionary.getSequenceIndex(name.as_deref())
    }
}

/// The dictionary's and the sequences' setters.
pub(super) const DICTIONARY_MISSING: &[&str] = &[
    "addAlternativeSequenceName",
    "addSequence",
    "addSequenceAlias",
    "setSequences",
];

impl JavaClass for Dictionary {
    const CLASS: &'static str = "htsjdk.samtools.SAMSequenceDictionary";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("size", |d, ()| d.dictionary.size())
            .method("isEmpty", |d, ()| d.dictionary.isEmpty())
            .method("getReferenceLength", |d, ()| {
                d.dictionary.getReferenceLength()
            })
            .scoped("getSequences", |d, (), context| {
                let count = d.dictionary.getSequences().len();
                let items = (0..count).map(|index| d.at(index, context)).collect();
                lend(fixed_list(items, context), "getSequences", context)
            })
            .scoped("getSequence", |d, (key,): (NameOrIndex,), context| {
                Ok(d.sequence(&key, context))
            })
            .method("getSequenceIndex", |d, (name,): (Text,)| d.index_of(&name))
            .method("md5", |d, ()| {
                d.dictionary.md5().map_err(Exception::argument)
            })
            .method("isSameDictionary", |d, (other,): (Instance<Self>,)| {
                let other = other.get();
                d.dictionary
                    .isSameDictionary(other.as_ref().map(|other| &*other.dictionary))
                    .map_err(Exception::argument)
            })
            .method("assertSameDictionary", |d, (other,): (Instance<Self>,)| {
                d.dictionary
                    .assertSameDictionary(&other.required()?.dictionary)
                    .map_err(|message| Exception::new("java.lang.AssertionError", message))
            })
            .unsupported(DICTIONARY_MISSING);
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        self.dictionary
            .toString()
            .map(Some)
            .map_err(Exception::argument)
    }
    fn same(&self, other: &Self) -> bool {
        self.dictionary.equals(&other.dictionary)
    }
    fn hash(&self) -> Option<i32> {
        Some(self.dictionary.hashCode())
    }
}

#[derive(Trace, Finalize, JsData)]
pub(crate) struct Sequence(#[unsafe_ignore_trace] pub(crate) SAMSequenceRecord);

pub(super) const SEQUENCE_MISSING: &[&str] = &[
    "addAlternativeSequenceName",
    "setAlternativeSequenceName",
    "setAssembly",
    "setDescription",
    "setMd5",
    "setSequenceIndex",
    "setSequenceLength",
    "setSpecies",
];

/// Getters of a field of the host object, whose results may borrow from it.
macro_rules! text_getters {
    ($class:expr, $field:tt, $($name:ident),+ $(,)?) => {
        $($class.getter(stringify!($name), |host, context| {
            host.$field.$name().into_script(context)
        });)+
    };
}
pub(super) use text_getters;

impl JavaClass for Sequence {
    const CLASS: &'static str = "htsjdk.samtools.SAMSequenceRecord";
    const LOCATABLE: bool = true;
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        text_getters!(
            class,
            0,
            getSequenceName,
            getSequenceLength,
            getSequenceIndex,
            getAssembly,
            getSpecies,
            getMd5,
            getDescription,
            hasAlternativeSequenceNames,
            getSAMString,
            getContig,
            getStart,
            getEnd,
        );
        class
            .getter("getAlternativeSequenceNames", |s, context| {
                JavaSet::changeable(s.0.getAlternativeSequenceNames(), context)
            })
            .getter("getAttributes", |s, context| {
                header_attributes(s.0.getAttributes(), context)
            })
            .method("getAttribute", |s, (key,): (Text,)| {
                key.as_deref()
                    .and_then(|key| s.0.getAttribute(key))
                    .map(str::to_owned)
            })
            .method("getId", |_, ()| {
                Err::<(), _>(Exception::new(
                    "java.lang.UnsupportedOperationException",
                    format!("Method not implemented for: class {}", Self::CLASS),
                ))
            })
            .method("isSameSequence", |s, (other,): (Instance<Self>,)| {
                let other = other.get();
                s.0.isSameSequence(other.as_ref().map(|other| &other.0))
                    .map_err(Exception::argument)
            })
            .scoped("clone", |s, (), context| {
                Ok(instance(Self(s.0.clone()), context).into())
            })
            .unsupported(SEQUENCE_MISSING)
            .unsupported(&["setAttribute"]);
        super::locatable::describe(class);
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
