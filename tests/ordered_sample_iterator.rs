use ruhtsjdk::htsjdk::variant::variantcontext::{
    GenotypeBuilder, GenotypesContext, GenotypesContextError as Error, LazyData,
    LazyGenotypesContext,
};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

fn deferred(counter: &Arc<AtomicUsize>, fail: bool) -> LazyGenotypesContext {
    let calls = counter.clone();
    LazyGenotypesContext::new(
        move |_: &()| {
            let count = calls.fetch_add(1, Ordering::SeqCst);
            if fail && count == 0 {
                return Err(Error::IllegalArgument("deferred".into()));
            }
            Ok(LazyData::new(
                vec![
                    Arc::new(GenotypeBuilder::withName("B").make()),
                    Arc::new(GenotypeBuilder::withName("A").make()),
                ],
                vec!["A".into(), "B".into()],
                [("A".into(), 1), ("B".into(), 0)].into(),
            ))
        },
        (),
        2,
    )
}

#[test]
fn empty_order_does_not_force_the_parser() {
    let calls = Arc::new(AtomicUsize::new(0));
    let g = deferred(&calls, true);
    let mut it = g.iterateInExplicitOrderLazy([]);
    assert!(!it.hasNext());
    assert_eq!(it.len(), 0);
    assert_eq!(it.remove(), Err(Error::UnsupportedOperation(None)));
    assert!(it.next().is_none());
    let e = it.nextOrError().unwrap_err();
    assert_eq!(e.className(), "java.util.NoSuchElementException");
    assert_eq!(e.getMessage(), None);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(g.isLazyWithData());
}
#[test]
fn a_failed_lookup_consumes_its_name_and_retries_on_the_next_one() {
    let calls = Arc::new(AtomicUsize::new(0));
    let g = deferred(&calls, true);
    let mut it = g.iterateInExplicitOrderLazy([Some("A"), Some("B"), Some("missing"), Some("B")]);
    assert!(it.hasNext() && it.hasNext());
    assert_eq!(it.len(), 4);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        it.nextOrError().unwrap_err(),
        Error::IllegalArgument("deferred".into())
    );
    assert!(g.isLazyWithData());
    assert_eq!(it.len(), 3);
    let b = it.nextOrError().unwrap().unwrap();
    assert_eq!(b.getSampleName(), Some("B"));
    assert!(it.next().unwrap().unwrap().is_none());
    assert_eq!(it.remove(), Err(Error::UnsupportedOperation(None)));
    assert!(Arc::ptr_eq(b, it.nextOrError().unwrap().unwrap()));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(!it.hasNext());
}
#[test]
fn natural_order_resolves_when_the_names_are_requested() {
    let calls = Arc::new(AtomicUsize::new(0));
    let g = deferred(&calls, true);
    assert!(matches!(
        g.iterateInSampleNameOrderLazy(),
        Err(Error::IllegalArgument(_))
    ));
    let it = g.iterateInSampleNameOrderLazy().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let samples: Vec<_> = it.map(|s| s.unwrap().unwrap().getSampleName()).collect();
    assert_eq!(samples, [Some("A"), Some("B")]);
}
#[test]
fn unnamed_and_missing_samples_are_distinct_and_original_api_is_unchanged() {
    let item = Arc::new(GenotypeBuilder::new().make());
    let g = GenotypesContext::fromGenotypes(vec![item.clone()]);
    let mut it = g.iterateInExplicitOrderLazy([None, Some("missing"), None]);
    assert!(Arc::ptr_eq(it.nextOrError().unwrap().unwrap(), &item));
    assert!(it.nextOrError().unwrap().is_none());
    assert!(Arc::ptr_eq(it.nextOrError().unwrap().unwrap(), &item));
    let calls = Arc::new(AtomicUsize::new(0));
    let deferred = deferred(&calls, true);
    assert!(deferred
        .iterateInExplicitOrder(Vec::<String>::new())
        .is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
