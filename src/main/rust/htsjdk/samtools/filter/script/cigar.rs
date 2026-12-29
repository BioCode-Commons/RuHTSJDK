//! Cigar, its elements and the alignment blocks as a script sees them.

use super::{
    alignment::problems,
    collections::{fixed_list, Constant, JavaEnum, JavaIterator},
    host::{instance, lend, ClassBuilder, Exception, Instance, IntoScript, JavaClass, New, Text},
};
use crate::htsjdk::samtools::{AlignmentBlock, Cigar, CigarElement, CigarOperator};
use boa_engine::{Context, JsData, JsObject, JsResult, JsValue};
use boa_gc::{Finalize, Trace};

impl JavaEnum for CigarOperator {
    const CLASS: &'static str = "htsjdk.samtools.CigarOperator";
    fn constant(self) -> &'static str {
        match self {
            Self::M => "M",
            Self::I => "I",
            Self::D => "D",
            Self::N => "N",
            Self::S => "S",
            Self::H => "H",
            Self::P => "P",
            Self::EQ => "EQ",
            Self::X => "X",
        }
    }
    fn position(self) -> i32 {
        self.enumToBinary()
    }
    fn display(self) -> String {
        self.toString()
    }
    fn describe(class: &mut ClassBuilder<'_, Constant<Self>>) {
        class
            .method("consumesReadBases", |o, ()| o.0.consumesReadBases())
            .method("consumesReferenceBases", |o, ()| {
                o.0.consumesReferenceBases()
            })
            .method("isClipping", |o, ()| o.0.isClipping())
            .method("isIndel", |o, ()| o.0.isIndel())
            .method("isIndelOrSkippedRegion", |o, ()| {
                o.0.isIndelOrSkippedRegion()
            })
            .method("isAlignment", |o, ()| o.0.isAlignment())
            .method("isPadding", |o, ()| o.0.isPadding());
    }
}

#[derive(Trace, Finalize, JsData)]
pub(super) struct ScriptCigar(#[unsafe_ignore_trace] pub(super) Cigar);

impl JavaClass for ScriptCigar {
    const CLASS: &'static str = "htsjdk.samtools.Cigar";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("numCigarElements", |c, ()| c.0.numCigarElements())
            .method("isEmpty", |c, ()| c.0.isEmpty())
            .method("getReferenceLength", |c, ()| c.0.getReferenceLength())
            .method("getPaddedReferenceLength", |c, ()| {
                c.0.getPaddedReferenceLength()
            })
            .method("getReadLength", |c, ()| c.0.getReadLength())
            .method("isLeftClipped", |c, ()| c.0.isLeftClipped())
            .method("isRightClipped", |c, ()| c.0.isRightClipped())
            .method("isClipped", |c, ()| c.0.isClipped())
            .method("getCigarElement", |c, (index,): (i32,)| {
                usize::try_from(index)
                    .ok()
                    .and_then(|index| c.0.getCigarElements().get(index))
                    .map(|element| New(Element(*element)))
                    .ok_or_else(|| Exception::bounds(index, c.0.getCigarElements().len()))
            })
            .method("getFirstCigarElement", |c, ()| {
                c.0.getFirstCigarElement().map(|e| New(Element(*e)))
            })
            .method("getLastCigarElement", |c, ()| {
                c.0.getLastCigarElement().map(|e| New(Element(*e)))
            })
            .getter("getCigarElements", |c, context| {
                lend(
                    fixed_list(c.items(context), context),
                    "getCigarElements",
                    context,
                )
            })
            .scoped("iterator", |c, (), context| {
                let items = c.items(context);
                New(JavaIterator::new(items)).into_script(context)
            })
            .method(
                "containsOperator",
                |c, (operator,): (Instance<Constant<CigarOperator>>,)| {
                    operator
                        .get()
                        .is_some_and(|operator| c.0.containsOperator(operator.0))
                },
            )
            .scoped("isValid", |c, (name, number): (Text, i64), context| {
                problems(c.0.isValid(name.as_deref(), number), context)
            })
            .unsupported(&["add"]);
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
    fn elements(object: &JsObject, context: &mut Context) -> JsResult<Option<Vec<JsValue>>> {
        Ok(object
            .downcast_ref::<Self>()
            .map(|cigar| cigar.items(context)))
    }
}
impl ScriptCigar {
    fn items(&self, context: &mut Context) -> Vec<JsValue> {
        self.0
            .getCigarElements()
            .iter()
            .map(|element| instance(Element(*element), context).into())
            .collect()
    }
}

#[derive(Trace, Finalize, JsData)]
struct Element(#[unsafe_ignore_trace] CigarElement);
impl JavaClass for Element {
    const CLASS: &'static str = "htsjdk.samtools.CigarElement";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("getLength", |e, ()| e.0.getLength())
            .getter("getOperator", |e, context| {
                Constant(e.0.getOperator()).into_script(context)
            });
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

#[derive(Trace, Finalize, JsData)]
pub(super) struct Block(#[unsafe_ignore_trace] pub(super) AlignmentBlock);
impl JavaClass for Block {
    const CLASS: &'static str = "htsjdk.samtools.AlignmentBlock";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class
            .method("getReadStart", |b, ()| b.0.getReadStart())
            .method("getReferenceStart", |b, ()| b.0.getReferenceStart())
            .method("getLength", |b, ()| b.0.getLength());
    }
}
