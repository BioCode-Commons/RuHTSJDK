//! The default methods of Locatable.

use super::host::{
    class_of, type_error, Argument, ClassBuilder, Exception, IntoScript, JavaClass, Text,
};
use crate::htsjdk::samtools::util::Locatable;
use boa_engine::{js_string, Context, JsObject, JsResult, JsValue};

/// The interval of any object with the methods of Locatable.
struct Interval {
    contig: Option<String>,
    start: i32,
    end: i32,
}
impl Locatable for Interval {
    fn getContig(&self) -> Option<&str> {
        self.contig.as_deref()
    }
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
}
impl Interval {
    fn of(object: &JsObject, context: &mut Context) -> JsResult<Self> {
        let mut call = |name| -> JsResult<JsValue> {
            object
                .get(name, context)?
                .as_callable()
                .ok_or_else(|| type_error("Not a Locatable"))?
                .call(&object.clone().into(), &[], context)
        };
        let contig = call(js_string!("getContig"))?;
        let start = call(js_string!("getStart"))?;
        let end = call(js_string!("getEnd"))?;
        Ok(Self {
            contig: Text::read(&contig, context)?.0,
            start: i32::read(&start, context)?,
            end: i32::read(&end, context)?,
        })
    }
}

struct Other(Option<Interval>);
impl Argument for Other {
    fn read(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        if value.is_null_or_undefined() {
            return Ok(Self(None));
        }
        let locatable = value
            .as_object()
            .filter(|object| class_of(object).is_some_and(|class| class.locatable));
        match locatable {
            Some(object) => Interval::of(&object, context).map(|other| Self(Some(other))),
            None => Err(Exception::cast(value, "htsjdk.samtools.util.Locatable").throw(context)),
        }
    }
}
impl Other {
    fn get(&self) -> Option<&dyn Locatable> {
        self.0.as_ref().map(|interval| interval as &dyn Locatable)
    }
}

/// Add the default methods to a class that implements Locatable.
pub(crate) fn describe<T: JavaClass>(class: &mut ClassBuilder<'_, T>) {
    class
        .on_object("getLengthOnReference", |object, (), context| {
            Interval::of(object, context)?
                .getLengthOnReference()
                .into_script(context)
        })
        .on_object("overlaps", |object, (other,): (Other,), context| {
            Interval::of(object, context)?
                .overlaps(other.get())
                .into_script(context)
        })
        .on_object("contains", |object, (other,): (Other,), context| {
            Interval::of(object, context)?
                .contains(other.get())
                .into_script(context)
        })
        .on_object("contigsMatch", |object, (other,): (Other,), context| {
            Interval::of(object, context)?
                .contigsMatch(other.get())
                .into_script(context)
        })
        .on_object(
            "withinDistanceOf",
            |object, (other, distance): (Other, i32), context| {
                Interval::of(object, context)?
                    .withinDistanceOf(other.get(), distance)
                    .into_script(context)
            },
        );
}
