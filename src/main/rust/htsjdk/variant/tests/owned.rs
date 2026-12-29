//! Records and builders that are consumed give what a copy of them gives.
use super::columns::codec;
use crate::htsjdk::variant::variantcontext::{
    Allele, GenotypeBuilder, GenotypesContext, VariantAttribute, VariantAttributes, VariantContext,
    VariantContextBuilder, VariantContextError, VariantContextUtils,
};
use crate::testing::{rounds, Random};
use std::collections::HashMap;

type Made = Result<VariantContext, VariantContextError>;

/// All that can be seen of a record, or its error
fn seen(made: Made) -> Result<String, String> {
    let record = made.map_err(|e| format!("{} {:?}", e.className(), e.getMessage()))?;
    let counts = [record.getHetCount(), record.getNoCallCount()].map(|n| n.unwrap());
    Ok(format!(
        "{} {:?} {:?} {:?} {:?} {counts:?} {:?}",
        record.toStringDecodeGenotypes().unwrap(),
        record.info_order(),
        record.filter_order(),
        record.getFiltersMaybeNull().map(|filters| filters.len()),
        record.isMonomorphicInSamples().unwrap(),
        (record.isFullyDecoded(), record.getSource(), record.getID()),
    ))
}

#[test]
fn consumed_records_give_the_records_of_a_builder() {
    let mut random = Random::new(3);
    let (mut good, mut bad) = (0, 0);
    let mut compare = |copied: Made, owned: Made, what: &str| {
        let (copied, owned) = (seen(copied), seen(owned));
        assert_eq!(copied, owned, "{what}");
        *if copied.is_ok() { &mut good } else { &mut bad } += 1;
    };
    for _ in 0..rounds(400) {
        let header = random.vcf_header();
        let mut codec = codec(&header).0;
        let line = random.vcf_columns(&header, true).join("\t");
        let mut read = || codec.decode(&line).unwrap_or_default();
        let (Some(first), Some(second)) = (read(), read()) else {
            continue;
        };
        if first.getGenotypes().decode().is_err() {
            continue;
        }
        // The caches of the first record must not go into the next one.
        second.getHetCount().unwrap();
        second.isMonomorphicInSamples().unwrap();
        second.info_order();
        let genotypes = || {
            let alleles = if line.len().is_multiple_of(5) {
                vec![Allele::REF_A, Allele::create("GGG", false).unwrap()]
            } else {
                vec![first.getReference().clone(), first.getAlleles()[0].clone()]
            };
            let genotype = GenotypeBuilder::withAlleles("a", alleles).make();
            GenotypesContext::fromGenotypes(vec![genotype.into()])
        };
        let filters = random.pick(&[
            None,
            Some(&[][..]),
            Some(&["b", "a", "b"][..]),
            Some(&["a", "c;d"][..]),
        ]);
        let change = |mut builder: VariantContextBuilder| {
            builder
                .attribute("new", 1)
                .rmAttribute("DP")
                .attribute("AaAa", 2);
            builder.validateInheritedGenotypes();
            builder.make()
        };
        let with_filters = |mut builder: VariantContextBuilder| {
            match filters {
                Some(filters) => builder.filters(filters),
                None => builder.unfiltered(),
            };
            builder
        };
        let owned_filters = filters.map(|names| names.iter().map(|s| (*s).to_owned()).collect());
        let from = VariantContextBuilder::fromVariant;
        let stale = random.one_in(2);
        let step = random.below(5);
        let what = format!("{step} {filters:?} {line}");
        match step {
            0 => compare(
                change(from(&first)),
                change(VariantContextBuilder::fromOwnedVariant(second)),
                &what,
            ),
            1 => {
                let mut builder = from(&first);
                builder.genotypes(genotypes());
                compare(
                    builder.makeOwned(),
                    second.withGenotypesOwned(genotypes()),
                    &what,
                );
            }
            2 => {
                let mut builder = with_filters(from(&first));
                builder.genotypes(genotypes());
                let owned = second.withFiltersOwned(owned_filters, Some(genotypes()));
                compare(builder.makeOwned(), owned, &what);
            }
            3 => {
                let builder = with_filters(from(&first));
                let owned = second.withFiltersOwned(owned_filters, None);
                compare(builder.makeOwned(), owned, &what);
            }
            _ => {
                let mut builder = from(&first);
                let counted =
                    VariantContextUtils::calculateChromosomeCountsForBuilder(&mut builder, stale);
                let owned = VariantContextBuilder::fromOwnedVariant(second);
                compare(
                    counted.and_then(|()| builder.makeOwned()),
                    owned.makeOwnedWithChromosomeCounts(stale),
                    &what,
                );
            }
        }
    }
    assert!(good > 200 && bad > 10, "{good} {bad}");
}

#[test]
fn undecoded_genotypes_are_given_only_to_their_only_owner() {
    let mut random = Random::new(4);
    let header = loop {
        let header = random.vcf_header();
        if header.samples.len() == 1 {
            break header;
        }
    };
    let mut codec = codec(&header).0;
    let line = "1\t100\t.\tA\tC\t.\t.\t.\tGT\t0/1";
    let mut record = codec.decode(line).unwrap().unwrap();
    let data = record.getUnsharedUnparsedGenotypeData::<String>();
    assert_eq!(data.as_deref().map(String::as_str), Some("GT\t0/1"));
    let copy = record.clone();
    assert!(record.getUnsharedUnparsedGenotypeData::<String>().is_none());
    drop(copy);
    assert!(record.getGenotypes().isLazyWithData());
    assert!(record
        .getUnsharedUnparsedGenotypeData::<Vec<u8>>()
        .is_none());
    record.getGenotypes().decode().unwrap();
    assert!(record.getUnsharedUnparsedGenotypeData::<String>().is_none());
}

/// Texts that nothing has read, values that something has read, and new ones
#[test]
fn attributes_change_like_a_hash_map() {
    let mut random = Random::new(15);
    let mut changed = 0;
    for _ in 0..rounds(300) {
        let header = random.vcf_header();
        let line = random.vcf_columns(&header, true).join("\t");
        let Ok(Some(record)) = codec(&header).0.decode(&line) else {
            continue;
        };
        let mut map = record.getAttributes().clone();
        let mut model: HashMap<String, VariantAttribute> = map.clone().into();
        assert_eq!(VariantAttributes::from(model.clone()), map);
        let order: Vec<_> = map.keys().map(str::to_owned).collect();
        for name in order.iter().map(String::as_str).chain(["none"]) {
            let found = map.get_key_value(name);
            let expected = model.get_key_value(name);
            assert_eq!(found, expected.map(|(key, value)| (&**key, value)));
            assert_eq!(map.get_mut(name), model.get_mut(name));
            if let (Some(a), Some(b)) = (map.get_mut(name), model.get_mut(name)) {
                if random.one_in(2) {
                    *a = VariantAttribute::Integer(-5);
                    *b = VariantAttribute::Integer(-5);
                    changed += 1;
                }
            }
        }
        let odd = |name: &str| name.bytes().map(usize::from).sum::<usize>() % 2 == 1;
        map.retain(|name, value| {
            if name == "DB" {
                *value = VariantAttribute::Integer(1);
            }
            odd(name)
        });
        model.retain(|name, value| {
            if name == "DB" {
                *value = VariantAttribute::Integer(1);
            }
            odd(name)
        });
        assert_eq!(HashMap::from(map.clone()), model);
        let left: Vec<_> = map.into_iter().map(|(name, _)| name).collect();
        let expected = order.into_iter().filter(|name| odd(name));
        assert_eq!(left, expected.collect::<Vec<_>>());
        // The record has kept its own values.
        assert_eq!(
            codec(&header)
                .0
                .decode(&line)
                .unwrap()
                .unwrap()
                .getAttributes(),
            record.getAttributes()
        );
    }
    assert!(changed > 100, "{changed}");
}
