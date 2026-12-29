//! java.util.stream for the functions of a script.
//!
//! A stream passes one element at a time through its steps, and stops as soon
//! as the result is known, so the functions of the script run in the same
//! order as in Java. Collectors need Java classes and aren't available.

use super::{
    collections::{callback, fixed_list, java_objects, JavaIterator},
    host::{lend, type_error, ClassBuilder, Exception, IntoScript, JavaClass, New, Omittable},
};
use boa_engine::{js_string, Context, JsData, JsObject, JsResult, JsValue};
use boa_gc::{Finalize, GcRefCell, Trace};
use std::cmp::Ordering;

#[derive(Clone, Trace, Finalize)]
enum Step {
    Filter(JsObject),
    Map(JsObject, #[unsafe_ignore_trace] Kind),
    Peek(JsObject),
    Limit(#[unsafe_ignore_trace] i64),
    Skip(#[unsafe_ignore_trace] i64),
    Distinct,
    Sorted(Option<JsObject>),
}

/// The primitive specializations convert the results of their functions.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Object,
    Int,
    Long,
    Double,
}

#[derive(Trace, Finalize, JsData)]
pub(crate) struct Stream {
    items: GcRefCell<Option<Vec<JsValue>>>,
    steps: Vec<Step>,
    #[unsafe_ignore_trace]
    kind: Kind,
}

pub(crate) fn stream(items: Vec<JsValue>, context: &mut Context) -> JsResult<JsValue> {
    New(Stream {
        items: GcRefCell::new(Some(items)),
        steps: Vec::new(),
        kind: Kind::Object,
    })
    .into_script(context)
}

type Sink<'a> = &'a mut dyn FnMut(JsValue, &mut Context) -> JsResult<bool>;

fn call(function: &JsObject, values: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    function.call(&JsValue::undefined(), values, context)
}

fn convert(value: JsValue, kind: Kind, context: &mut Context) -> JsResult<JsValue> {
    Ok(match kind {
        Kind::Object => value,
        Kind::Int => value.to_i32(context)?.into(),
        Kind::Long => (value.to_number(context)?.trunc()).into(),
        Kind::Double => value.to_number(context)?.into(),
    })
}

/// Natural order of strings, numbers and Comparable objects.
fn natural_order(a: &JsValue, b: &JsValue, context: &mut Context) -> JsResult<Ordering> {
    if let (Some(a), Some(b)) = (a.as_string(), b.as_string()) {
        return Ok(a.iter().cmp(b.iter()));
    }
    if let (Some(a), Some(b)) = (a.as_number(), b.as_number()) {
        return Ok(a.total_cmp(&b));
    }
    let compare = a
        .as_object()
        .map(|object| object.get(js_string!("compareTo"), context))
        .transpose()?
        .and_then(|method| method.as_callable());
    match compare {
        Some(compare) => {
            let sign = compare.call(a, std::slice::from_ref(b), context)?;
            Ok(sign.to_i32(context)?.cmp(&0))
        }
        None => Err(Exception::cast(a, "java.lang.Comparable").throw(context)),
    }
}

fn order(
    a: &JsValue,
    b: &JsValue,
    comparator: Option<&JsObject>,
    context: &mut Context,
) -> JsResult<Ordering> {
    match comparator {
        Some(function) => Ok(call(function, &[a.clone(), b.clone()], context)?
            .to_i32(context)?
            .cmp(&0)),
        None => natural_order(a, b, context),
    }
}

/// A stable sort whose comparison can fail.
pub(super) fn sorted(
    items: Vec<JsValue>,
    comparator: Option<&JsObject>,
    context: &mut Context,
) -> JsResult<Vec<JsValue>> {
    let mut result: Vec<JsValue> = Vec::with_capacity(items.len());
    for item in items {
        let (mut low, mut high) = (0, result.len());
        while low < high {
            let middle = low.midpoint(high);
            if order(&item, &result[middle], comparator, context)?.is_lt() {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        result.insert(low, item);
    }
    Ok(result)
}

/// Pass the items through the steps until the sink returns false.
fn run(items: Vec<JsValue>, steps: &[Step], context: &mut Context, sink: Sink<'_>) -> JsResult<()> {
    // Sorting needs all elements of the part before it.
    if let Some(index) = steps.iter().rposition(|s| matches!(s, Step::Sorted(_))) {
        let mut before = Vec::new();
        run(items, &steps[..index], context, &mut |item, _| {
            before.push(item);
            Ok(true)
        })?;
        if let Step::Sorted(comparator) = &steps[index] {
            before = sorted(before, comparator.as_ref(), context)?;
        }
        return run(before, &steps[index + 1..], context, sink);
    }
    let mut counts = vec![0i64; steps.len()];
    let mut seen: Vec<Vec<JsValue>> = vec![Vec::new(); steps.len()];
    'items: for mut item in items {
        let exhausted = steps
            .iter()
            .zip(&counts)
            .any(|(step, count)| matches!(step, Step::Limit(limit) if count >= limit));
        if exhausted {
            break;
        }
        for (index, step) in steps.iter().enumerate() {
            match step {
                Step::Filter(test) => {
                    if !call(test, std::slice::from_ref(&item), context)?.to_boolean() {
                        continue 'items;
                    }
                }
                Step::Map(function, kind) => {
                    let result = call(function, &[item], context)?;
                    item = convert(result, *kind, context)?;
                }
                Step::Peek(action) => {
                    call(action, std::slice::from_ref(&item), context)?;
                }
                Step::Limit(limit) => {
                    if counts[index] >= *limit {
                        continue 'items;
                    }
                    counts[index] += 1;
                }
                Step::Skip(skip) => {
                    counts[index] += 1;
                    if counts[index] <= *skip {
                        continue 'items;
                    }
                }
                Step::Distinct => {
                    let known = seen[index]
                        .iter()
                        .any(|other| super::host::java_equals(&item, other));
                    if known {
                        continue 'items;
                    }
                    seen[index].push(item.clone());
                }
                Step::Sorted(_) => {}
            }
        }
        if !sink(item, context)? {
            break;
        }
    }
    Ok(())
}

impl Stream {
    fn take(&self, context: &mut Context) -> JsResult<Vec<JsValue>> {
        let items = self.items.borrow_mut().take();
        items.ok_or_else(|| {
            Exception::new(
                "java.lang.IllegalStateException",
                "stream has already been operated upon or closed",
            )
            .throw(context)
        })
    }
    fn then(&self, step: Option<Step>, kind: Kind, context: &mut Context) -> JsResult<JsValue> {
        let items = self.take(context)?;
        let mut steps = self.steps.clone();
        steps.extend(step);
        New(Self {
            items: GcRefCell::new(Some(items)),
            steps,
            kind,
        })
        .into_script(context)
    }
    fn finish(&self, context: &mut Context, sink: Sink<'_>) -> JsResult<()> {
        let items = self.take(context)?;
        run(items, &self.steps, context, sink)
    }
    fn collect(&self, context: &mut Context) -> JsResult<Vec<JsValue>> {
        let mut result = Vec::new();
        self.finish(context, &mut |item, _| {
            result.push(item);
            Ok(true)
        })?;
        Ok(result)
    }
    fn matches(&self, test: &JsValue, stop: bool, context: &mut Context) -> JsResult<bool> {
        let test = callback(test)?;
        let mut found = false;
        self.finish(context, &mut |item, context| {
            found = call(&test, &[item], context)?.to_boolean() == stop;
            Ok(!found)
        })?;
        Ok(found)
    }
    fn first(&self, context: &mut Context) -> JsResult<JsValue> {
        let mut first = None;
        self.finish(context, &mut |item, _| {
            first = Some(item);
            Ok(false)
        })?;
        JavaOptional::new(first, self.kind).into_script(context)
    }
    fn extreme(
        &self,
        comparator: Option<JsValue>,
        wanted: Ordering,
        context: &mut Context,
    ) -> JsResult<JsValue> {
        let comparator = comparator.as_ref().map(callback).transpose()?;
        let mut best: Option<JsValue> = None;
        self.finish(context, &mut |item, context| {
            let better = match &best {
                Some(known) => order(&item, known, comparator.as_ref(), context)? == wanted,
                None => true,
            };
            if better {
                best = Some(item);
            }
            Ok(true)
        })?;
        JavaOptional::new(best, self.kind).into_script(context)
    }
    fn count(&self, context: &mut Context) -> JsResult<JsValue> {
        // The number of elements is known if no step can change it. Java then
        // doesn't run the functions of the pipeline.
        let known = self
            .steps
            .iter()
            .all(|step| matches!(step, Step::Map(..) | Step::Peek(_) | Step::Sorted(_)));
        if known {
            return (self.take(context)?.len() as i64).into_script(context);
        }
        let mut count = 0i64;
        self.finish(context, &mut |_, _| {
            count += 1;
            Ok(true)
        })?;
        count.into_script(context)
    }
    fn sum(&self, context: &mut Context) -> JsResult<JsValue> {
        let kind = self.kind;
        if kind == Kind::Object {
            return Err(type_error("sum is only defined for a stream of numbers"));
        }
        let mut total = 0.0;
        self.finish(context, &mut |item, context| {
            total += item.to_number(context)?;
            Ok(true)
        })?;
        Ok(if kind == Kind::Int {
            JsValue::from(total).to_i32(context)?.into()
        } else {
            total.into()
        })
    }
    fn average(&self, context: &mut Context) -> JsResult<JsValue> {
        let (mut total, mut count) = (0.0, 0u32);
        self.finish(context, &mut |item, context| {
            total += item.to_number(context)?;
            count += 1;
            Ok(true)
        })?;
        let average = (count > 0).then(|| JsValue::from(total / f64::from(count)));
        JavaOptional::new(average, Kind::Double).into_script(context)
    }
    fn reduce(
        &self,
        first: JsValue,
        second: Option<JsValue>,
        context: &mut Context,
    ) -> JsResult<JsValue> {
        let (mut value, function) = match &second {
            Some(function) => (Some(first), callback(function)?),
            None => (None, callback(&first)?),
        };
        self.finish(context, &mut |item, context| {
            value = Some(match value.take() {
                Some(known) => call(&function, &[known, item], context)?,
                None => item,
            });
            Ok(true)
        })?;
        match (second, value) {
            (Some(_), Some(value)) => Ok(value),
            (_, value) => JavaOptional::new(value, self.kind).into_script(context),
        }
    }
}

macro_rules! mapping {
    ($class:ident, $($name:literal => $kind:expr),+ $(,)?) => {$(
        $class.scoped($name, |s, (f,): (JsValue,), context| {
            let step = Step::Map(callback(&f)?, $kind);
            s.then(Some(step), $kind, context)
        });
    )+};
}

pub(super) const STREAM_MISSING: &[&str] = &[
    "collect",
    "dropWhile",
    "flatMap",
    "flatMapToInt",
    "mapMulti",
    "parallel",
    "spliterator",
    "summaryStatistics",
    "takeWhile",
];

impl JavaClass for Stream {
    const CLASS: &'static str = "java.util.stream.Stream";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        mapping!(class,
            "map" => Kind::Object,
            "mapToObj" => Kind::Object,
            "mapToInt" => Kind::Int,
            "mapToLong" => Kind::Long,
            "mapToDouble" => Kind::Double,
        );
        class
            .scoped("filter", |s, (f,): (JsValue,), context| {
                s.then(Some(Step::Filter(callback(&f)?)), s.kind, context)
            })
            .scoped("peek", |s, (f,): (JsValue,), context| {
                s.then(Some(Step::Peek(callback(&f)?)), s.kind, context)
            })
            .scoped("limit", |s, (n,): (i64,), context| {
                s.then(Some(Step::Limit(n)), s.kind, context)
            })
            .scoped("skip", |s, (n,): (i64,), context| {
                s.then(Some(Step::Skip(n)), s.kind, context)
            })
            .scoped("distinct", |s, (), context| {
                s.then(Some(Step::Distinct), s.kind, context)
            })
            .scoped("sorted", |s, (f,): (Omittable<JsValue>,), context| {
                let comparator = f.0.as_ref().map(callback).transpose()?;
                s.then(Some(Step::Sorted(comparator)), s.kind, context)
            })
            .scoped("boxed", |s, (), context| {
                s.then(None, Kind::Object, context)
            })
            .scoped("asDoubleStream", |s, (), context| {
                s.then(None, Kind::Double, context)
            })
            .scoped("asLongStream", |s, (), context| {
                s.then(None, Kind::Long, context)
            })
            .scoped("sequential", |s, (), context| s.then(None, s.kind, context))
            .scoped("unordered", |s, (), context| s.then(None, s.kind, context))
            .scoped("count", |s, (), context| s.count(context))
            .scoped("anyMatch", |s, (f,): (JsValue,), context| {
                s.matches(&f, true, context).map(JsValue::from)
            })
            .scoped("allMatch", |s, (f,): (JsValue,), context| {
                s.matches(&f, false, context).map(|found| (!found).into())
            })
            .scoped("noneMatch", |s, (f,): (JsValue,), context| {
                s.matches(&f, true, context).map(|found| (!found).into())
            })
            .scoped("findFirst", |s, (), context| s.first(context))
            .scoped("findAny", |s, (), context| s.first(context))
            .scoped("min", |s, (f,): (Omittable<JsValue>,), context| {
                s.extreme(f.0, Ordering::Less, context)
            })
            .scoped("max", |s, (f,): (Omittable<JsValue>,), context| {
                s.extreme(f.0, Ordering::Greater, context)
            })
            .scoped("sum", |s, (), context| s.sum(context))
            .scoped("average", |s, (), context| s.average(context))
            .scoped(
                "reduce",
                |s, (first, second): (JsValue, Omittable<JsValue>), context| {
                    s.reduce(first, second.0, context)
                },
            )
            .scoped("toArray", |s, (), context| {
                let items = s.collect(context)?;
                java_objects(items, context)
            })
            .scoped("toList", |s, (), context| {
                let items = s.collect(context)?;
                lend(fixed_list(items, context), "toList", context)
            })
            .scoped("iterator", |s, (), context| {
                let items = s.collect(context)?;
                New(JavaIterator::new(items)).into_script(context)
            })
            .unsupported(STREAM_MISSING);
        for name in ["forEach", "forEachOrdered"] {
            class.scoped(name, |s, (f,): (JsValue,), context| {
                let action = callback(&f)?;
                s.finish(context, &mut |item, context| {
                    call(&action, &[item], context)?;
                    Ok(true)
                })?;
                Ok(JsValue::null())
            });
        }
    }
}

/// java.util.Optional and its variants for numbers.
#[derive(Trace, Finalize, JsData)]
struct JavaOptional {
    value: Option<JsValue>,
    #[unsafe_ignore_trace]
    kind: Kind,
}
impl JavaOptional {
    fn new(value: Option<JsValue>, kind: Kind) -> New<Self> {
        New(Self { value, kind })
    }
    fn get(&self) -> Result<JsValue, Exception> {
        self.value
            .clone()
            .ok_or_else(|| Exception::new("java.util.NoSuchElementException", "No value present"))
    }
}
impl JavaClass for JavaOptional {
    const CLASS: &'static str = "java.util.Optional";
    fn describe(class: &mut ClassBuilder<'_, Self>) {
        class.function(
            "toString",
            boa_engine::NativeFunction::from_copy_closure(|this, _, context| {
                let object = this.as_object();
                let Some((value, kind)) = object.as_ref().and_then(|object| {
                    let optional = object.downcast_ref::<Self>()?;
                    Some((optional.value.clone(), optional.kind))
                }) else {
                    return Err(Exception::cast(this, Self::CLASS).throw(context));
                };
                let name = match kind {
                    Kind::Object => "Optional",
                    Kind::Int => "OptionalInt",
                    Kind::Long => "OptionalLong",
                    Kind::Double => "OptionalDouble",
                };
                match value {
                    Some(value) => {
                        let value = value.to_string(context)?.to_std_string_lossy();
                        format!("{name}[{value}]").into_script(context)
                    }
                    None => format!("{name}.empty").into_script(context),
                }
            }),
        );
        for name in ["get", "getAsInt", "getAsLong", "getAsDouble", "orElseThrow"] {
            class.method(name, |o, ()| o.get());
        }
        class
            .method("isPresent", |o, ()| o.value.is_some())
            .method("isEmpty", |o, ()| o.value.is_none())
            .method("orElse", |o, (other,): (JsValue,)| {
                o.value.clone().unwrap_or(other)
            })
            .scoped("orElseGet", |o, (f,): (JsValue,), context| match &o.value {
                Some(value) => Ok(value.clone()),
                None => call(&callback(&f)?, &[], context),
            })
            .scoped("ifPresent", |o, (f,): (JsValue,), context| {
                if let Some(value) = &o.value {
                    call(&callback(&f)?, std::slice::from_ref(value), context)?;
                }
                Ok(JsValue::null())
            });
    }
}
