//! GenotypesContext, Genotype and GenotypeLikelihoods as a script sees them.

use super::{
    super::super::{
        Genotype, GenotypeError, GenotypeLikelihoods, GenotypeLikelihoodsError, GenotypeType,
        GenotypesContext, GenotypesContextError, VariantAttribute, VariantContextError,
    },
    variant::{
        allele_object, attribute, name_value, AlleleArgument, Alleles, CallArgument, Variant,
    },
};
use crate::htsjdk::samtools::filter::script::{
    collections::{
        elements, enums, hash_order, list_of, live_list, map, Constant, Entries, Items, JavaEnum,
        JavaIterable, JavaIterator, JavaSet, NameSet, Names,
    },
    host::{
        instance, lend, lend_value, Argument, ClassBuilder, Exception, Instance, IntoScript,
        JavaClass, New, Omittable, Text,
    },
    NameOrIndex,
};
use boa_engine::{Context, JsData, JsObject, JsResult, JsValue};
use boa_gc::{Finalize, Gc, GcRefCell, Trace};
use std::sync::Arc;

impl From<GenotypesContextError> for Exception {
    fn from(error: GenotypesContextError) -> Self {
        VariantContextError::from(error).into()
    }
}
impl From<GenotypeError> for Exception {
    fn from(error: GenotypeError) -> Self {
        VariantContextError::from(error).into()
    }
}
impl From<GenotypeLikelihoodsError> for Exception {
    fn from(error: GenotypeLikelihoodsError) -> Self {
        VariantContextError::from(error).into()
    }
}

enums!(GenotypeType => "htsjdk.variant.variantcontext.GenotypeType");

// --------------------------------------------------------------- collection

/// The genotypes of a site. They are decoded when the script asks for more
/// than their number, and each one becomes an object when it is used.
#[derive(Trace, Finalize, JsData)]
pub(super) struct Calls {
    #[unsafe_ignore_trace]
    genotypes: Arc<GenotypesContext>,
    alleles: Option<Gc<Alleles>>,
    objects: GcRefCell<Vec<Option<JsObject>>>,
    /// The collection that this one is a part of. It has the same objects.
    whole: Option<JsObject>,
}

type Checked<T> = Result<T, GenotypesContextError>;

impl Calls {
    pub(super) fn new(
        genotypes: Arc<GenotypesContext>,
        alleles: Option<Gc<Alleles>>,
        whole: Option<JsObject>,
    ) -> Self {
        Self {
            genotypes,
            alleles,
            objects: GcRefCell::default(),
            whole,
        }
    }

    fn checked<T>(result: Checked<T>, context: &mut Context) -> JsResult<T> {
        result.map_err(|error| Exception::from(error).throw(context))
    }
    fn all(&self, context: &mut Context) -> JsResult<&[Arc<Genotype>]> {
        Self::checked(self.genotypes.getGenotypes(), context)
    }

    fn at(&self, index: usize, genotype: &Arc<Genotype>, context: &mut Context) -> JsValue {
        if let Some(Some(known)) = self.objects.borrow().get(index) {
            return known.clone().into();
        }
        let whole = self.whole.as_ref();
        if let Some(whole) = whole.and_then(|whole| whole.downcast_ref::<Self>()) {
            // The part has decoded the genotypes, so this can't fail.
            if let Ok(known) = whole.known(genotype, context) {
                if !known.is_null() {
                    return known;
                }
            }
        }
        let call = Call {
            genotype: Arc::clone(genotype),
            siblings: self.alleles.clone(),
            alleles: GcRefCell::default(),
            depths: GcRefCell::default(),
            likelihoods: GcRefCell::default(),
        };
        let object = instance(call, context);
        let mut objects = self.objects.borrow_mut();
        if objects.len() <= index {
            objects.resize(index + 1, None);
        }
        objects[index] = Some(object.clone());
        object.into()
    }

    /// The object of a genotype that a method of the collection returned.
    fn known(&self, genotype: &Arc<Genotype>, context: &mut Context) -> JsResult<JsValue> {
        let position = self
            .all(context)?
            .iter()
            .position(|other| Arc::ptr_eq(other, genotype));
        Ok(position.map_or(JsValue::null(), |index| self.at(index, genotype, context)))
    }

    fn items(&self, context: &mut Context) -> JsResult<Vec<JsValue>> {
        let genotypes = self.all(context)?;
        Ok(genotypes
            .iter()
            .enumerate()
            .map(|(index, genotype)| self.at(index, genotype, context))
            .collect())
    }

    /// GenotypesContext.get for a position or a sample name.
    pub(super) fn find(&self, key: &NameOrIndex, context: &mut Context) -> JsResult<JsValue> {
        match key {
            NameOrIndex::Index(index) => {
                let genotype = Self::checked(self.genotypes.get(*index), context)?;
                Ok(self.at(*index as usize, genotype, context))
            }
            NameOrIndex::Name(name) => {
                let found = self.genotypes.getBySample(name.as_deref());
                match Self::checked(found, context)? {
                    Some(genotype) => self.known(genotype, context),
                    None => Ok(JsValue::null()),
                }
            }
        }
    }

    /// The names in the iteration order of Java's map.
    pub(super) fn sample_names(&self, context: &mut Context) -> JsResult<JsValue> {
        let genotypes = self.all(context)?;
        let names: Vec<_> = genotypes.iter().map(|g| g.getSampleName()).collect();
        let order = hash_order(&names, names.len());
        JavaSet::changeable(
            order.into_iter().map(|index| name_value(names[index])),
            context,
        )
    }

    pub(super) fn sorted_names(&self, context: &mut Context) -> JsResult<JsValue> {
        let names = Self::checked(self.genotypes.getSampleNamesOrderedByName(), context)?;
        let names = names.iter().map(|name| name_value(name.as_deref()));
        let names = live_list(names.collect(), context);
        lend(names, "getSampleNamesOrderedByName", context)
    }

    /// The genotypes by name, or in the order of the given names.
    pub(super) fn ordered(&self, names: Option<Names>, context: &mut Context) -> JsResult<JsValue> {
        let genotypes: Vec<_> = match names {
            None => Self::checked(self.genotypes.iterateInSampleNameOrder(), context)?
                .map(Some)
                .collect(),
            Some(names) => {
                let names = names.0.iter().map(Option::as_deref);
                Self::checked(
                    self.genotypes.iterateInExplicitOptionalOrder(names),
                    context,
                )?
            }
        };
        let items = genotypes
            .into_iter()
            .map(|genotype| match genotype {
                Some(genotype) => self.known(genotype, context),
                None => Ok(JsValue::null()),
            })
            .collect::<JsResult<Vec<_>>>()?;
        JavaIterable::new(items).into_script(context)
    }
}

pub(in super::super) const GENOTYPES_MISSING: &[&str] = &["getUnparsedGenotypeData"];

/// Every mutator first tests whether the collection can be changed.
const MUTATORS: &[&str] = &[
    "add",
    "addAll",
    "clear",
    "remove",
    "removeAll",
    "replace",
    "retainAll",
    "set",
];

impl JavaClass for Calls {
    const CLASS: &'static str = "htsjdk.variant.variantcontext.GenotypesContext";
    const INDEXED: bool = true;

    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class.collection_methods();
        class
            .method("size", |g, ()| g.genotypes.size())
            .method("isEmpty", |g, ()| g.genotypes.isEmpty())
            .property("length", |g, _| Ok(g.genotypes.size().into()))
            .method("decode", |g, ()| g.genotypes.decode())
            .unsupported(GENOTYPES_MISSING)
            .method("isMutable", |g, ()| g.genotypes.isMutable())
            .method("isLazyWithData", |g, ()| g.genotypes.isLazyWithData())
            .on_object("immutable", |object, (), _| Ok(object.clone().into()))
            .method("checkImmutability", |g, ()| g.genotypes.checkImmutability())
            .method("getMaxPloidy", |g, (default,): (i32,)| {
                g.genotypes.getMaxPloidy(default)
            })
            .scoped("get", |g, (key,): (NameOrIndex,), context| {
                g.find(&key, context)
            })
            .getter("getSampleNames", |g, context| g.sample_names(context))
            .getter("getSampleNamesOrderedByName", |g, context| {
                g.sorted_names(context)
            })
            .method("containsSample", |g, (name,): (Text,)| {
                g.genotypes.containsSample(name.as_deref())
            })
            .method("containsSamples", |g, (names,): (Names,)| {
                g.genotypes
                    .containsOptionalSamples(names.0.iter().map(Option::as_deref))
            })
            .on_object(
                "subsetToSamples",
                |object, (names,): (NameSet,), context| {
                    let Some(calls) = object.downcast_ref::<Self>() else {
                        return Ok(JsValue::null());
                    };
                    let part = calls.genotypes.subsetToSamples(&names.0);
                    let part = Self::checked(part, context)?.into();
                    let part = Self::new(part, calls.alleles.clone(), Some(object.clone()));
                    Ok(instance(part, context).into())
                },
            )
            .scoped(
                "iterateInSampleNameOrder",
                |g, (names,): (Omittable<Names>,), context| g.ordered(names.0, context),
            )
            .scoped("iterator", |g, (), context| {
                let items = g.items(context)?;
                New(JavaIterator::new(items)).into_script(context)
            })
            .method("listIterator", |_, _: (Omittable<i32>,)| {
                Err::<(), _>(Exception::without_message(
                    "java.lang.UnsupportedOperationException",
                ))
            });
        for name in MUTATORS {
            class.method(name, |_, _: (Omittable<JsValue>, Omittable<JsValue>)| {
                Err::<(), _>(Exception::new(
                    "java.lang.UnsupportedOperationException",
                    "GenotypeMap is currently immutable, but a mutator method was invoked on it",
                ))
            });
        }
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.genotypes.toString()?))
    }
    fn elements(object: &JsObject, context: &mut Context) -> JsResult<Option<Vec<JsValue>>> {
        match object.downcast_ref::<Self>() {
            Some(calls) => calls.items(context).map(Some),
            None => Ok(None),
        }
    }
    fn element(object: &JsObject, index: u32, context: &mut Context) -> JsResult<JsValue> {
        let Some(calls) = object.downcast_ref::<Self>() else {
            return Ok(JsValue::undefined());
        };
        if index as i32 >= calls.genotypes.size() {
            return Ok(JsValue::undefined());
        }
        calls.find(&NameOrIndex::Index(index as i32), context)
    }
}

// ----------------------------------------------------------------- genotype

#[derive(Trace, Finalize, JsData)]
pub(super) struct Call {
    #[unsafe_ignore_trace]
    genotype: Arc<Genotype>,
    /// The alleles of the site.
    siblings: Option<Gc<Alleles>>,
    alleles: GcRefCell<Option<JsObject>>,
    depths: GcRefCell<Option<JsObject>>,
    likelihoods: GcRefCell<Option<JsObject>>,
}

struct ExtendedEntries(Arc<Genotype>);
impl Entries for ExtendedEntries {
    fn keys(&self) -> Vec<String> {
        self.0.attribute_order()
    }
    fn value(&self, key: &str, context: &mut Context) -> JsResult<Option<JsValue>> {
        self.0
            .getExtendedAttribute(key)
            .map(|value| attribute(&value, context))
            .transpose()
    }
}

impl Call {
    fn allele_items(&self, context: &mut Context) -> Vec<JsValue> {
        self.genotype
            .getAlleles()
            .iter()
            .map(|allele| match &self.siblings {
                Some(siblings) => siblings.find(allele, context).into(),
                None => allele_object(allele, context).into(),
            })
            .collect()
    }
    fn allele_list(&self, context: &mut Context) -> JsObject {
        if let Some(known) = &*self.alleles.borrow() {
            return known.clone();
        }
        let items = self.allele_items(context);
        let object = live_list(items, context);
        *self.alleles.borrow_mut() = Some(object.clone());
        object
    }
    /// One of the arrays, which is the same object for every call.
    fn array(
        cell: &GcRefCell<Option<JsObject>>,
        values: Option<&[i32]>,
        method: &'static str,
        context: &mut Context,
    ) -> JsResult<JsValue> {
        let known = cell.borrow().clone();
        let value = match (known, values) {
            (Some(known), _) => known.into(),
            (None, values) => {
                let value = values.map(<[i32]>::to_vec).into_script(context)?;
                *cell.borrow_mut() = value.as_object();
                value
            }
        };
        lend_value(value, method, context)
    }
    fn any_attribute(&self, key: &str, context: &mut Context) -> JsResult<JsValue> {
        match self.genotype.getAnyAttribute(key) {
            Some(VariantAttribute::Alleles(_)) => {
                lend(self.allele_list(context), "getAnyAttribute", context)
            }
            // AD and PL come as a new List.
            Some(VariantAttribute::Integers(items)) => list_of(items, context),
            Some(value) => attribute(&value, context),
            None => Ok(JsValue::null()),
        }
    }
}

macro_rules! getters {
    ($class:expr, $($name:ident),+ $(,)?) => {
        $($class.method(stringify!($name), |g, ()| g.genotype.$name());)+
    };
}

impl JavaClass for Call {
    const CLASS: &'static str = "htsjdk.variant.variantcontext.FastGenotype";

    #[allow(deprecated)]
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        getters!(
            class,
            hasRefAllele,
            hasAltAllele,
            getPloidy,
            isPhased,
            getDP,
            getGQ,
            hasPL,
            hasAD,
            hasGQ,
            hasDP,
            isHom,
            isHomRef,
            isHomVar,
            isHet,
            isHetNonRef,
            isNoCall,
            isCalled,
            isMixed,
            isAvailable,
            hasLikelihoods,
            getLikelihoodsString,
            isNonInformative,
            isFiltered,
            hasLog10PError,
            getLog10PError,
            getPhredScaledQual,
            toBriefString,
        );
        class
            .getter("getSampleName", |g, context| {
                g.genotype.getSampleName().into_script(context)
            })
            .getter("getFilters", |g, context| {
                g.genotype.getFilters().into_script(context)
            })
            .getter("getAD", |g, context| {
                Self::array(&g.depths, g.genotype.getAD(), "getAD", context)
            })
            .getter("getPL", |g, context| {
                Self::array(&g.likelihoods, g.genotype.getPL(), "getPL", context)
            })
            .getter("getType", |g, context| {
                Constant(g.genotype.getType()).into_script(context)
            })
            .getter("getAlleles", |g, context| {
                lend(g.allele_list(context), "getAlleles", context)
            })
            .scoped("getAllele", |g, (index,): (i32,), context| {
                if let Err(error) = g.genotype.getAllele(index) {
                    return Err(Exception::from(error).throw(context));
                }
                g.allele_list(context).get(index as u32, context)
            })
            .method("countAllele", |g, (allele,): (AlleleArgument,)| {
                allele
                    .get()
                    .map_or(0, |allele| g.genotype.countAllele(&allele.0))
            })
            .method("getLikelihoods", |g, ()| {
                g.genotype.getLikelihoods().map(|l| New(Likelihoods(l)))
            })
            .method("getGenotypeString", |g, (ignore,): (Omittable<bool>,)| {
                g.genotype
                    .getGenotypeStringWithReferenceState(ignore.0.unwrap_or(true))
            })
            .method("compareTo", |g, (other,): (CallArgument,)| {
                Ok::<_, Exception>(g.genotype.compareTo(&other.required()?.genotype)?)
            })
            .method(
                "sameGenotype",
                |g, (other, ignore): (CallArgument, Omittable<bool>)| {
                    other.required().map(|other| {
                        g.genotype
                            .sameGenotypeWithPhase(&other.genotype, ignore.0.unwrap_or(true))
                    })
                },
            )
            .getter("getExtendedAttributes", |g, context| {
                let entries = ExtendedEntries(Arc::clone(&g.genotype));
                map(std::rc::Rc::new(entries), context)
            })
            .method("hasExtendedAttribute", |g, (key,): (Text,)| {
                key.as_deref()
                    .is_some_and(|key| g.genotype.hasExtendedAttribute(key))
            })
            .scoped(
                "getExtendedAttribute",
                |g, (key, default): (Text, Omittable<JsValue>), context| {
                    let value = key
                        .as_deref()
                        .and_then(|key| g.genotype.getExtendedAttribute(key));
                    match value {
                        Some(value) => attribute(&value, context),
                        None => Ok(default.0.unwrap_or(JsValue::null())),
                    }
                },
            )
            .method("hasAnyAttribute", |g, (key,): (Text,)| {
                g.genotype.hasAnyAttribute(&key.0.unwrap_or_default())
            })
            .scoped("getAnyAttribute", |g, (key,): (Text,), context| {
                g.any_attribute(&key.0.unwrap_or_default(), context)
            })
            .method("getAttributeAsString", |g, (key, default): (Text, Text)| {
                g.genotype
                    .getAttributeAsString(&key.0.unwrap_or_default(), default.as_deref())
            })
            .method("getAttributeAsInt", |g, (key, default): (Text, i32)| {
                g.genotype
                    .getAttributeAsInt(&key.0.unwrap_or_default(), default)
            })
            .method("getAttributeAsDouble", |g, (key, default): (Text, f64)| {
                g.genotype
                    .getAttributeAsDouble(&key.0.unwrap_or_default(), default)
            });
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.genotype.toString()))
    }
}

// -------------------------------------------------------------- likelihoods

pub(in super::super) const LIKELIHOODS_MISSING: &[&str] = &["getAsMap"];

#[derive(Trace, Finalize, JsData)]
struct Likelihoods(#[unsafe_ignore_trace] GenotypeLikelihoods);

impl JavaClass for Likelihoods {
    const CLASS: &'static str = "htsjdk.variant.variantcontext.GenotypeLikelihoods";

    #[allow(deprecated)]
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .getter("getAsVector", |l, context| {
                let values = l.0.getAsVector().map(|values| values.map(<[f64]>::to_vec));
                lend_value(values.into_script(context)?, "getAsVector", context)
            })
            .getter("getAsPLs", |l, context| {
                lend_value(l.0.getAsPLs().into_script(context)?, "getAsPLs", context)
            })
            .method("getAsString", |l, ()| l.0.getAsString().map(str::to_owned))
            .scoped(
                "getLog10GQ",
                |l, (genotype, site): (JsValue, Omittable<JsValue>), context| {
                    let quality = match site.0 {
                        None => {
                            let kind: Instance<Constant<GenotypeType>> =
                                Instance::read(&genotype, context)?;
                            kind.required()
                                .and_then(|kind| Ok(l.0.getLog10GQByType(kind.0)?))
                        }
                        Some(site) => {
                            let call = CallArgument::read(&genotype, context)?;
                            let alleles = site_alleles(&site, context)?;
                            call.required().and_then(|call| {
                                Ok(l.0.getLog10GQ(call.genotype.getAlleles(), alleles)?)
                            })
                        }
                    };
                    quality.into_script(context)
                },
            )
            .unsupported(LIKELIHOODS_MISSING);
    }
    fn text(&self) -> Result<Option<String>, Exception> {
        Ok(Some(self.0.toString()?))
    }
    fn same(&self, other: &Self) -> bool {
        self.0.equals(&other.0).unwrap_or(false)
    }
    fn hash(&self) -> Option<i32> {
        self.0.hashCode().ok()
    }
}

/// The alleles of a VariantContext, or a List of alleles.
fn site_alleles(
    site: &JsValue,
    context: &mut Context,
) -> JsResult<Vec<super::super::super::Allele>> {
    if let Some(object) = site.as_object() {
        if let Some(variant) = object.downcast_ref::<Variant>() {
            return Ok(variant.context().getAlleles().to_vec());
        }
    }
    let Items(items) = match elements(site, context)? {
        Some(items) => Items(items),
        None => return Err(Exception::cast(site, "java.util.List").throw(context)),
    };
    items
        .iter()
        .map(|item| {
            let allele = AlleleArgument::read(item, context)?;
            let allele = allele.required().map(|allele| allele.0.clone());
            allele.map_err(|error| error.throw(context))
        })
        .collect()
}
