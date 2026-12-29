//! VariantContext, CommonInfo and Allele as a script sees them.

use super::{
    super::super::{
        Allele, AlleleError, CommonInfo, CommonInfoError, StructuralVariantType, VariantAttribute,
        VariantContext, VariantContextError, VariantType,
    },
    genotype::{Call, Calls},
    header::Header,
};
use crate::htsjdk::samtools::filter::script::{
    ambiguous,
    collections::{
        double_list, enums, fixed_list, list_of, live_doubles, live_list, map, Constant, Entries,
        Items, JavaEnum, JavaSet, NameSet, Names,
    },
    host::{
        class_of, instance, is_array, lend, lend_value, unique, Argument, Bytes, Character,
        ClassBuilder, Exception, Instance, IntoScript, JavaClass, New, Omittable, Text,
    },
    locatable, NameOrIndex,
};
use boa_engine::{Context, JsData, JsObject, JsResult, JsString, JsValue};
use boa_gc::{Finalize, Gc, GcRefCell, Trace};
use std::rc::Rc;

macro_rules! exceptions {
    ($($type:ty),+) => {$(
        impl From<$type> for Exception {
            fn from(error: $type) -> Self {
                VariantContextError::from(error).into()
            }
        }
    )+};
}
exceptions!(AlleleError, CommonInfoError);
impl From<VariantContextError> for Exception {
    fn from(error: VariantContextError) -> Self {
        Self::from_error(error.className(), error.getMessage(), error.clone())
    }
}

enums!(
    VariantType => "htsjdk.variant.variantcontext.VariantContext$Type",
    StructuralVariantType => "htsjdk.variant.variantcontext.StructuralVariantType",
);

// ------------------------------------------------------------------- alleles

#[derive(Trace, Finalize, JsData)]
pub(super) struct ScriptAllele(#[unsafe_ignore_trace] pub(super) Allele);

/// An allele of one base, a no-call or a spanning deletion. HTSJDK has one
/// object for each of them, which a script can compare with ==.
#[derive(PartialEq)]
struct OneBase {
    base: u8,
    reference: bool,
}

/// The object for an allele.
pub(super) fn allele_object(allele: &Allele, context: &mut Context) -> JsObject {
    match allele.getDisplayBases() {
        [base] => {
            let key = OneBase {
                base: base.to_ascii_uppercase(),
                reference: allele.isReference(),
            };
            unique(key, context, |context| {
                instance(ScriptAllele(allele.clone()), context)
            })
        }
        _ => instance(ScriptAllele(allele.clone()), context),
    }
}

/// The alleles of a site. A genotype refers to the same objects.
#[derive(Trace, Finalize)]
pub(super) struct Alleles {
    #[unsafe_ignore_trace]
    record: Rc<VariantContext>,
    objects: GcRefCell<Vec<Option<JsObject>>>,
}
impl Alleles {
    fn new(record: Rc<VariantContext>) -> Gc<Self> {
        Gc::new(Self {
            record,
            objects: GcRefCell::default(),
        })
    }
    fn at(&self, index: usize, context: &mut Context) -> JsObject {
        if let Some(Some(known)) = self.objects.borrow().get(index) {
            return known.clone();
        }
        let object = allele_object(&self.record.getAlleles()[index], context);
        let mut objects = self.objects.borrow_mut();
        objects.resize(self.record.getAlleles().len(), None);
        objects[index] = Some(object.clone());
        object
    }
    /// The object for an allele of a genotype.
    pub(super) fn find(&self, allele: &Allele, context: &mut Context) -> JsObject {
        let known = self
            .record
            .getAlleles()
            .iter()
            .position(|other| other.equals(allele));
        match known {
            Some(index) => self.at(index, context),
            None => allele_object(allele, context),
        }
    }
}

/// Bases given as text or as a byte[].
struct Bases(Vec<u8>);
impl Argument for Bases {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        if let Some(text) = value.as_string() {
            return Ok(Self(text.to_std_string_lossy().into_bytes()));
        }
        if !value.as_object().is_some_and(|object| object.is_array()) {
            return Err(ambiguous(context));
        }
        let Items(items) = Items::read(value, context)?;
        items
            .iter()
            .map(|item| item.to_int8(context).map(|byte| byte as u8))
            .collect::<JsResult<_>>()
            .map(Self)
    }
}

/// The argument of Allele.basesMatch.
enum BasesOrAllele {
    Bases(Vec<u8>),
    Allele(Instance<ScriptAllele>),
}
impl Argument for BasesOrAllele {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        if value
            .as_object()
            .is_some_and(|object| object.is::<ScriptAllele>())
        {
            return Instance::read(value, context).map(Self::Allele);
        }
        Bases::read(value, context).map(|bases| Self::Bases(bases.0))
    }
}

impl JavaClass for ScriptAllele {
    const CLASS: &'static str = "htsjdk.variant.variantcontext.SimpleAllele";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("isNoCall", |a, ()| a.0.isNoCall())
            .method("isCalled", |a, ()| a.0.isCalled())
            .method("isReference", |a, ()| a.0.isReference())
            .method("isNonReference", |a, ()| a.0.isNonReference())
            .method("isSymbolic", |a, ()| a.0.isSymbolic())
            .method("isBreakpoint", |a, ()| a.0.isBreakpoint())
            .method("isSingleBreakend", |a, ()| a.0.isSingleBreakend())
            .method("isNonRefAllele", |a, ()| a.0.isNonRefAllele())
            .method("getBaseString", |a, ()| a.0.getBaseString())
            .method("getDisplayString", |a, ()| a.0.getDisplayString())
            .getter("getBases", |a, context| {
                let bases = Bytes(a.0.getBases()).into_script(context)?;
                lend_value(bases, "getBases", context)
            })
            .getter("getDisplayBases", |a, context| {
                let bases = Bytes(a.0.getDisplayBases()).into_script(context)?;
                lend_value(bases, "getDisplayBases", context)
            })
            .method("length", |a, ()| a.0.length())
            .method("compareTo", |a, (other,): (Instance<Self>,)| {
                other.required().map(|other| a.0.compareTo(&other.0))
            })
            .method("isPrefixOf", |a, (other,): (Instance<Self>,)| {
                Ok::<_, Exception>(a.0.isPrefixOf(&other.required()?.0)?)
            })
            .method("basesMatch", |a, (other,): (BasesOrAllele,)| match other {
                BasesOrAllele::Bases(bases) => Ok(a.0.basesMatch(&bases)),
                BasesOrAllele::Allele(other) => {
                    other.required().map(|other| a.0.basesMatchAllele(&other.0))
                }
            })
            .on_object(
                "equals",
                |object, (other, ignore): (JsValue, Omittable<bool>), _| {
                    let other = other.as_object();
                    let equal = match (
                        object.downcast_ref::<Self>(),
                        other
                            .as_ref()
                            .and_then(|other| other.downcast_ref::<Self>()),
                    ) {
                        (Some(a), Some(b)) => {
                            a.0.equalsWithReferenceState(&b.0, ignore.0.unwrap_or(false))
                        }
                        _ => false,
                    };
                    Ok(equal.into())
                },
            );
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

// ---------------------------------------------------------------- attributes

/// The Java object that an attribute holds.
pub(super) fn attribute(value: &VariantAttribute, context: &mut Context) -> JsResult<JsValue> {
    use VariantAttribute as Value;
    match value {
        Value::Null => Ok(JsValue::null()),
        Value::Missing => ".".into_script(context),
        Value::String(v) => v.as_str().into_script(context),
        Value::Integer(v) => v.into_script(context),
        Value::Long(v) => v.into_script(context),
        Value::Float(v) => v.into_script(context),
        Value::Double(v) => v.into_script(context),
        Value::Boolean(v) => v.into_script(context),
        Value::Character(v) => {
            // VCF fields hold characters of the basic plane only.
            Character(u16::try_from(u32::from(*v)).unwrap_or(u16::MAX)).into_script(context)
        }
        Value::Allele(v) => Ok(allele_object(v, context).into()),
        Value::Likelihoods(v) => v.getAsString().ok().into_script(context),
        Value::List(items) => {
            let items = items
                .iter()
                .map(|item| attribute(item, context))
                .collect::<JsResult<_>>()?;
            lend(live_list(items, context), "getAttribute", context)
        }
        Value::Alleles(items) => {
            let items = items
                .iter()
                .map(|allele| allele_object(allele, context).into())
                .collect();
            lend(live_list(items, context), "getAttribute", context)
        }
        Value::Integers(items) => {
            let items = items.iter().copied().map(JsValue::from).collect();
            lend(live_list(items, context), "getAttribute", context)
        }
        Value::Doubles(items) => lend(live_doubles(items, context), "getAttribute", context),
    }
}

struct InfoEntries(Rc<VariantContext>);
impl Entries for InfoEntries {
    fn keys(&self) -> Vec<String> {
        self.0.info_order().to_vec()
    }
    fn count(&self) -> usize {
        self.0.getAttributes().len()
    }
    fn value(&self, key: &str, context: &mut Context) -> JsResult<Option<JsValue>> {
        self.0
            .getAttribute(key)
            .map(|value| attribute(value, context))
            .transpose()
    }
}

/// A class with the attribute, filter and quality methods of CommonInfo.
trait HasInfo: JavaClass {
    fn record(&self) -> &Rc<VariantContext>;
    fn info(&self) -> &CommonInfo {
        self.record().getCommonInfo()
    }
}

fn info_methods<T: HasInfo>(class: &mut ClassBuilder<'_, T>) {
    class
        .method("filtersWereApplied", |v, ()| v.info().filtersWereApplied())
        .method("isFiltered", |v, ()| v.info().isFiltered())
        .method("isNotFiltered", |v, ()| v.info().isNotFiltered())
        .method("hasLog10PError", |v, ()| v.info().hasLog10PError())
        .method("getLog10PError", |v, ()| v.info().getLog10PError())
        .method("getPhredScaledQual", |v, ()| v.info().getPhredScaledQual())
        .getter("getFilters", |v, context| {
            JavaSet::of(filter_names(v.record()), context)
        })
        .getter("getFiltersMaybeNull", |v, context| {
            if v.info().filtersWereApplied() {
                JavaSet::changeable(filter_names(v.record()), context)
            } else {
                Ok(JsValue::null())
            }
        })
        .getter("getAttributes", |v, context| {
            map(Rc::new(InfoEntries(Rc::clone(v.record()))), context)
        })
        .method("hasAttribute", |v, (key,): (Text,)| {
            key.as_deref().is_some_and(|key| v.info().hasAttribute(key))
        })
        .scoped(
            "getAttribute",
            |v, (key, default): (Text, Omittable<JsValue>), context| match key
                .as_deref()
                .and_then(|key| v.info().getAttribute(key))
            {
                Some(value) => attribute(value, context),
                None => Ok(default.0.unwrap_or(JsValue::null())),
            },
        )
        .scoped("getAttributeAsList", |v, (key,): (Text,), context| {
            let value = key.as_deref().and_then(|key| v.info().getAttribute(key));
            let items = match value {
                None => Vec::new(),
                Some(value) => {
                    // The List of the attribute itself, or one around its value.
                    let value = attribute(value, context)?;
                    if value.as_object().is_some_and(|object| is_array(&object)) {
                        return Ok(value);
                    }
                    vec![value]
                }
            };
            lend(fixed_list(items, context), "getAttributeAsList", context)
        })
        .scoped(
            "getAttributeAsStringList",
            |v, (key, default): (Text, Text), context| {
                let key = key.0.unwrap_or_default();
                let items = v.info().getAttributeAsStringList(&key, default.as_deref());
                list_of(items, context)
            },
        )
        .scoped(
            "getAttributeAsIntList",
            |v, (key, default): (Text, i32), context| {
                let key = key.0.unwrap_or_default();
                match v.info().getAttributeAsIntList(&key, default) {
                    Ok(items) => list_of(items, context),
                    Err(error) => Err(Exception::from(error).throw(context)),
                }
            },
        )
        .scoped(
            "getAttributeAsDoubleList",
            |v, (key, default): (Text, f64), context| {
                let key = key.0.unwrap_or_default();
                match v.info().getAttributeAsDoubleList(&key, default) {
                    Ok(items) => Ok(double_list(items, context).into()),
                    Err(error) => Err(Exception::from(error).throw(context)),
                }
            },
        )
        .method("getAttributeAsString", |v, (key, default): (Text, Text)| {
            let key = key.0.unwrap_or_default();
            v.info().getAttributeAsString(&key, default.as_deref())
        })
        .method("getAttributeAsInt", |v, (key, default): (Text, i32)| {
            let key = key.0.unwrap_or_default();
            v.info().getAttributeAsInt(&key, default)
        })
        .method("getAttributeAsDouble", |v, (key, default): (Text, f64)| {
            let key = key.0.unwrap_or_default();
            v.info().getAttributeAsDouble(&key, default)
        })
        .method(
            "getAttributeAsBoolean",
            |v, (key, default): (Text, bool)| {
                let key = key.0.unwrap_or_default();
                v.info().getAttributeAsBoolean(&key, default)
            },
        );
}

/// Filter names in the iteration order of Java's set.
fn filter_names(record: &VariantContext) -> Vec<&str> {
    record.filter_order().iter().map(String::as_str).collect()
}

#[derive(Trace, Finalize, JsData)]
struct Info(#[unsafe_ignore_trace] Rc<VariantContext>);
impl HasInfo for Info {
    fn record(&self) -> &Rc<VariantContext> {
        &self.0
    }
}
/// Methods that a script can't use, for the check before the first record.
pub(in super::super) const INFO_MISSING: &[&str] = &[
    "addFilter",
    "addFilters",
    "putAttribute",
    "putAttributes",
    "removeAttribute",
    "setAttributes",
    "setLog10PError",
    "setName",
];
impl JavaClass for Info {
    const CLASS: &'static str = "htsjdk.variant.variantcontext.CommonInfo";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        info_methods(class);
        class
            .getter("getName", |i, context| {
                i.info().getName().into_script(context)
            })
            .method("getNumAttributes", |i, ()| i.info().getNumAttributes())
            .unsupported(INFO_MISSING)
            .unsupported(&["clearAttributes"]);
    }
}

// ------------------------------------------------------------------- variant

/// The record under test, or one that a method has derived from it.
#[derive(Trace, Finalize, JsData)]
pub(in super::super) struct Variant {
    #[unsafe_ignore_trace]
    record: Rc<VariantContext>,
    alleles: GcRefCell<Option<Gc<Alleles>>>,
    allele_list: GcRefCell<Option<JsObject>>,
    calls: GcRefCell<Option<JsObject>>,
}

impl HasInfo for Variant {
    fn record(&self) -> &Rc<VariantContext> {
        &self.record
    }
}

impl Variant {
    pub(in super::super) fn new(record: Rc<VariantContext>) -> Self {
        Self {
            record,
            alleles: GcRefCell::default(),
            allele_list: GcRefCell::default(),
            calls: GcRefCell::default(),
        }
    }
    pub(super) fn context(&self) -> &Rc<VariantContext> {
        &self.record
    }

    fn alleles(&self) -> Gc<Alleles> {
        self.alleles
            .borrow_mut()
            .get_or_insert_with(|| Alleles::new(Rc::clone(&self.record)))
            .clone()
    }

    fn all_alleles(&self, context: &mut Context) -> JsObject {
        if let Some(known) = &*self.allele_list.borrow() {
            return known.clone();
        }
        let items = (0..self.record.getAlleles().len())
            .map(|index| self.alleles().at(index, context).into())
            .collect();
        let object = live_list(items, context);
        *self.allele_list.borrow_mut() = Some(object.clone());
        object
    }

    /// The object of an allele that a method of the record returned.
    fn allele(&self, allele: Option<&Allele>, context: &mut Context) -> JsValue {
        allele.map_or(JsValue::null(), |allele| {
            self.alleles().find(allele, context).into()
        })
    }

    /// The genotypes, still undecoded.
    fn calls(&self, context: &mut Context) -> JsObject {
        if let Some(known) = &*self.calls.borrow() {
            return known.clone();
        }
        let calls = Calls::new(self.record.sharedGenotypes(), Some(self.alleles()), None);
        let object = instance(calls, context);
        *self.calls.borrow_mut() = Some(object.clone());
        object
    }
    fn with_calls<R>(
        &self,
        context: &mut Context,
        read: impl FnOnce(&Calls, &mut Context) -> JsResult<R>,
    ) -> JsResult<R> {
        let object = self.calls(context);
        let calls = object
            .downcast_ref::<Calls>()
            .ok_or_else(|| ambiguous(context))?;
        read(&calls, context)
    }
}

/// The argument of getGenotypes. A script array becomes one text, because
/// Nashorn prefers the overload with a String.
enum Samples {
    One(Option<String>),
    Several(Vec<String>),
}
impl Argument for Samples {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        if value.as_object().is_some_and(|o| class_of(&o).is_some()) {
            return NameSet::read(value, context).map(|names| Self::Several(names.0));
        }
        if value.is_null_or_undefined() {
            return Err(ambiguous(context));
        }
        Text::read(value, context).map(|name| Self::One(name.0))
    }
}

/// The first argument of getCalledChrCount.
enum AlleleOrSamples {
    Allele(Instance<ScriptAllele>),
    Samples(Vec<String>),
}
impl Argument for AlleleOrSamples {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        if value.is_null_or_undefined() {
            return Err(ambiguous(context));
        }
        if value
            .as_object()
            .is_some_and(|object| object.is::<ScriptAllele>())
        {
            return Instance::read(value, context).map(Self::Allele);
        }
        NameSet::read(value, context).map(|names| Self::Samples(names.0))
    }
}

macro_rules! getters {
    ($class:expr, $($name:ident),+ $(,)?) => {
        $($class.method(stringify!($name), |v, ()| v.record.$name());)+
    };
}
macro_rules! texts {
    ($class:expr, $($name:ident),+ $(,)?) => {
        $($class.getter(stringify!($name), |v, context| {
            v.record.$name().into_script(context)
        });)+
    };
}

impl JavaClass for Variant {
    const CLASS: &'static str = "htsjdk.variant.variantcontext.VariantContext";
    const LOCATABLE: bool = true;

    fn describe(class: &mut ClassBuilder<'_, Self>) {
        getters!(
            class,
            getStart,
            getEnd,
            hasID,
            emptyID,
            isBiallelic,
            getNAlleles,
            getNSamples,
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
            isFullyDecoded,
            isMonomorphicInSamples,
            isPolymorphicInSamples,
            getNoCallCount,
            getHomRefCount,
            getHetCount,
            getHomVarCount,
            getMixedCount,
            validateAlternateAlleles,
            validateChromosomeCounts,
            toStringDecodeGenotypes,
            toStringWithoutGenotypes,
        );
        texts!(class, getContig, getID, getSource);
        info_methods(class);
        class
            .getter("getChr", |v, context| {
                v.record.getContig().into_script(context)
            })
            .method("getCommonInfo", |v, ()| New(Info(Rc::clone(&v.record))))
            .scoped("getType", |v, (ignore,): (Omittable<bool>,), context| {
                let kind = match ignore.0 {
                    Some(ignore) => v.record.getTypeIgnoringNonRef(ignore),
                    None => v.record.getType(),
                };
                Constant(kind).into_script(context)
            })
            .getter("getStructuralVariantType", |v, context| {
                match v.record.getStructuralVariantType() {
                    Ok(kind) => kind.map(Constant).into_script(context),
                    Err(error) => Err(Exception::from(error).throw(context)),
                }
            })
            .getter("getIndelLengths", |v, context| {
                match v.record.getIndelLengths() {
                    Some(lengths) => list_of(lengths, context),
                    None => Ok(JsValue::null()),
                }
            });
        Self::describe_alleles(class);
        Self::describe_genotypes(class);
        locatable::describe(class);
    }

    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.record.toString()?))
    }
}

impl Variant {
    fn describe_alleles(class: &mut ClassBuilder<'_, Self>) {
        type Other = Instance<ScriptAllele>;
        class
            .getter("getReference", |v, context| {
                Ok(v.alleles().at(0, context).into())
            })
            .getter("getAlleles", |v, context| {
                lend(v.all_alleles(context), "getAlleles", context)
            })
            .getter("getAlternateAlleles", |v, context| {
                let items = (1..v.record.getAlleles().len())
                    .map(|index| v.alleles().at(index, context).into())
                    .collect();
                lend(live_list(items, context), "getAlternateAlleles", context)
            })
            .scoped("getAlternateAllele", |v, (index,): (i32,), context| match v
                .record
                .getAlternateAllele(index)
            {
                Ok(_) => Ok(v.alleles().at((index + 1) as usize, context).into()),
                Err(error) => Err(Exception::from(error).throw(context)),
            })
            .scoped("getAllele", |v, (bases,): (Bases,), context| {
                Ok(v.allele(v.record.getAllele(&bases.0), context))
            })
            .getter("getAltAlleleWithHighestAlleleCount", |v, context| {
                match v.record.getAltAlleleWithHighestAlleleCount() {
                    Ok(allele) => Ok(v.allele(allele, context)),
                    Err(error) => Err(Exception::from(error).throw(context)),
                }
            })
            .method(
                "hasAllele",
                |v, (allele, ignore): (Other, Omittable<bool>)| {
                    allele.required().map(|allele| {
                        v.record
                            .hasAlleleWithReferenceState(&allele.0, ignore.0.unwrap_or(false))
                    })
                },
            )
            .method(
                "hasAlternateAllele",
                |v, (allele, ignore): (Other, Omittable<bool>)| {
                    allele.required().map(|allele| {
                        v.record.hasAlternateAlleleWithReferenceState(
                            &allele.0,
                            ignore.0.unwrap_or(false),
                        )
                    })
                },
            )
            .method("getAlleleIndex", |v, (allele,): (Other,)| {
                allele
                    .get()
                    .map_or(-1, |allele| v.record.getAlleleIndex(&allele.0))
            })
            .scoped("getAlleleIndices", |v, (alleles,): (Items,), context| {
                let mut indices = Vec::with_capacity(alleles.0.len());
                for allele in &alleles.0 {
                    let allele = Other::read(allele, context)?;
                    indices.push(
                        allele
                            .get()
                            .map_or(-1, |allele| v.record.getAlleleIndex(&allele.0)),
                    );
                }
                list_of(indices, context)
            })
            .method("hasSameAllelesAs", |v, (other,): (Instance<Self>,)| {
                other
                    .required()
                    .map(|other| v.record.hasSameAllelesAs(&other.record))
            })
            .method(
                "hasSameAlternateAllelesAs",
                |v, (other,): (Instance<Self>,)| {
                    other
                        .required()
                        .map(|other| v.record.hasSameAlternateAllelesAs(&other.record))
                },
            )
            .method(
                "validateReferenceBases",
                |v, (reported, observed): (Other, Other)| {
                    let reported = reported.get();
                    v.record.validateReferenceBases(
                        reported.as_ref().map(|allele| &allele.0),
                        &observed.required()?.0,
                    )?;
                    Ok::<_, Exception>(())
                },
            )
            .method("validateRSIDs", |v, (names,): (Names,)| {
                let names = names.0.into_iter().flatten().collect();
                v.record.validateRSIDs(Some(&names))
            })
            .method(
                "extraStrictValidation",
                |v, (reported, observed, names): (Other, Other, Names)| {
                    let reported = reported.get();
                    let names = names.0.into_iter().flatten().collect();
                    v.record.extraStrictValidation(
                        reported.as_ref().map(|allele| &allele.0),
                        &observed.required()?.0,
                        Some(&names),
                    )?;
                    Ok::<_, Exception>(())
                },
            );
        for name in [
            "getGLIndecesOfAlternateAllele",
            "getGLIndicesOfAlternateAllele",
        ] {
            class.method(name, |v, (allele,): (Other,)| {
                let indices = v
                    .record
                    .getGLIndicesOfAlternateAllele(&allele.required()?.0)?;
                Ok::<_, Exception>(indices.to_vec())
            });
        }
    }

    fn describe_genotypes(class: &mut ClassBuilder<'_, Self>) {
        class
            .method(
                "hasGenotypes",
                |v, (samples,): (Omittable<Names>,)| match samples.0 {
                    None => Ok(v.record.hasGenotypes()),
                    Some(names) => {
                        let names: Vec<_> = names.0.into_iter().flatten().collect();
                        v.record
                            .hasGenotypesForSamples(names.iter().map(String::as_str))
                    }
                },
            )
            .scoped(
                "getGenotypes",
                |v, (samples,): (Omittable<Samples>,), context| {
                    let part = match samples.0 {
                        None => return Ok(v.calls(context).into()),
                        Some(Samples::One(name)) => {
                            let name = name.unwrap_or_default();
                            v.record.getGenotypesForSample(&name)
                        }
                        Some(Samples::Several(names)) => v.record.getGenotypesForSamples(&names),
                    };
                    match part {
                        Ok(part) => {
                            let whole = Some(v.calls(context));
                            let part = Calls::new(part.into(), Some(v.alleles()), whole);
                            Ok(instance(part, context).into())
                        }
                        Err(error) => Err(Exception::from(error).throw(context)),
                    }
                },
            )
            .scoped("getGenotype", |v, (key,): (NameOrIndex,), context| {
                // A position is only checked against the number of samples.
                if let NameOrIndex::Index(index) = key {
                    if index >= v.record.getNSamples() {
                        return Ok(JsValue::null());
                    }
                }
                v.with_calls(context, |calls, context| calls.find(&key, context))
            })
            .method("hasGenotype", |v, (name,): (Text,)| {
                v.record.hasGenotype(name.as_deref())
            })
            .getter("getSampleNames", |v, context| {
                v.with_calls(context, Calls::sample_names)
            })
            .getter("getSampleNamesOrderedByName", |v, context| {
                v.with_calls(context, Calls::sorted_names)
            })
            .getter("getGenotypesOrderedByName", |v, context| {
                v.with_calls(context, |calls, context| calls.ordered(None, context))
            })
            .scoped("getGenotypesOrderedBy", |v, (names,): (Names,), context| {
                v.with_calls(context, |calls, context| {
                    calls.ordered(Some(names), context)
                })
            })
            .method(
                "getCalledChrCount",
                |v, (first, samples): (Omittable<AlleleOrSamples>, Omittable<NameSet>)| {
                    let count = match (first.0, samples.0) {
                        (None, _) => v.record.getCalledChrCount()?,
                        (Some(AlleleOrSamples::Samples(names)), _) => {
                            v.record.getCalledChrCountForSamples(&names)?
                        }
                        (Some(AlleleOrSamples::Allele(allele)), None) => {
                            v.record.getCalledChrCountForAllele(&allele.required()?.0)?
                        }
                        (Some(AlleleOrSamples::Allele(allele)), Some(names)) => {
                            v.record.getCalledChrCountForAlleleAndSamples(
                                &allele.required()?.0,
                                names.0.iter().map(String::as_str),
                            )?
                        }
                    };
                    Ok::<_, Exception>(count)
                },
            )
            .method("getMaxPloidy", |v, (default,): (i32,)| {
                v.record.getMaxPloidy(default)
            })
            .method("subContextFromSample", |v, (name,): (Text,)| {
                let part = v.record.subContextFromSample(&name.0.unwrap_or_default())?;
                Ok::<_, Exception>(New(Self::new(Rc::new(part))))
            })
            .method(
                "subContextFromSamples",
                |v, (names, rederive): (NameSet, Omittable<bool>)| {
                    let part = match rederive.0 {
                        None => v.record.subContextFromSamples(&names.0)?,
                        Some(rederive) => v
                            .record
                            .subContextFromSamplesWithAlleles(&names.0, rederive)?,
                    };
                    Ok::<_, Exception>(New(Self::new(Rc::new(part))))
                },
            )
            .scoped(
                "calcVCFGenotypeKeys",
                |v, (header,): (Instance<Header>,), context| {
                    let keys = header
                        .required()
                        .and_then(|header| Ok(v.record.calcVCFGenotypeKeys(header.header())?));
                    match keys {
                        Ok(keys) => list_of(keys, context),
                        Err(error) => Err(error.throw(context)),
                    }
                },
            )
            .method(
                "fullyDecode",
                |v, (header, lenient): (Instance<Header>, bool)| {
                    let decoded = v.record.fullyDecode(header.required()?.header(), lenient)?;
                    Ok::<_, Exception>(New(Self::new(Rc::new(decoded))))
                },
            );
    }
}

/// The text of a sample name that can be null.
pub(super) fn name_value(name: Option<&str>) -> JsValue {
    name.map_or(JsValue::null(), |name| JsString::from(name).into())
}

pub(super) type AlleleArgument = Instance<ScriptAllele>;
pub(super) type CallArgument = Instance<Call>;
