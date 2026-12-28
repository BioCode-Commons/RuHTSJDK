use ruhtsjdk::htsjdk::variant::variantcontext::{GenotypeBuilder, VariantAttribute as Value};
#[test]
fn no_attributes_is_the_unmodifiable_empty_map() {
    let b = GenotypeBuilder::withName("A");
    let a = b.make().getExtendedAttributesView();
    let c = b.makeWithShallowCopy().getExtendedAttributesView();
    assert!(a.isSameMap(&c) && a.isEmpty());
    for e in [
        a.put("K", 1).unwrap_err(),
        a.remove("K").unwrap_err(),
        a.clear().unwrap_err(),
    ] {
        assert_eq!(e.className(), "java.lang.UnsupportedOperationException");
        assert_eq!(e.getMessage(), None);
    }
    assert!(a.isEmpty());
}
#[test]
fn snapshots_are_separate_and_retained_maps_see_edits_in_both_directions() {
    let mut b = GenotypeBuilder::withName("A");
    b.attribute("K", 1).unwrap();
    let g = b.make();
    let snapshot = g.getExtendedAttributes();
    let a = g.getExtendedAttributesView();
    let another = b.make().getExtendedAttributesView();
    let copy = b.makeWithShallowCopy().getExtendedAttributesView();
    assert!(a.isSameMap(&another) && !a.isSameMap(&copy));
    b.attribute("K", 2).unwrap();
    assert_eq!(a.get("K"), Some(2.into()));
    assert_eq!(a.put("K", 3).unwrap(), Some(2.into()));
    assert_eq!(snapshot.get("K"), Some(&1.into()));
    assert_eq!(copy.get("K"), Some(1.into()));
    assert_eq!(b.make().getExtendedAttribute("K"), Some(3.into()));
    assert_eq!(another.remove("K").unwrap(), Some(3.into()));
    assert!(!g.hasExtendedAttribute("K"));
    assert!(a.isEmpty());
}
#[test]
fn a_cleared_map_remains_mutable_and_does_not_follow_builder_replacement() {
    let mut b = GenotypeBuilder::new();
    b.attribute("K", Value::Null).unwrap();
    let a = b.make().getExtendedAttributesView();
    assert!(a.containsKey("K"));
    assert_eq!(a.get("K"), Some(Value::Null));
    assert_eq!(a.get("other"), None);
    a.clear().unwrap();
    let copy = b.makeWithShallowCopy().getExtendedAttributesView();
    copy.put("K", 2).unwrap();
    a.put("K", 3).unwrap();
    b.noAttributes().attribute("K", 4).unwrap();
    assert_eq!(b.make().getExtendedAttribute("K"), Some(4.into()));
    b.reset(false);
    assert!(b.make().getExtendedAttributesView().isEmpty());
    assert_eq!(a.snapshot().get("K"), Some(&3.into()));
    assert_eq!(copy.get("K"), Some(2.into()));
}
#[test]
fn consuming_a_genotype_with_a_retained_map_makes_a_separate_builder() {
    let mut b = GenotypeBuilder::new();
    b.attribute("K", 1).unwrap();
    let g = b.into_genotype();
    let view = g.getExtendedAttributesView();
    let detached = GenotypeBuilder::fromOwnedGenotype(g);
    view.put("K", 2).unwrap();
    assert_eq!(detached.make().getExtendedAttribute("K"), Some(1.into()));
    assert_eq!(view.get("K"), Some(2.into()));
}
