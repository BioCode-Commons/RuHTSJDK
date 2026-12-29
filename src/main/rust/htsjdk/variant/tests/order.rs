//! The order of variants when the header does not name all contigs.
use crate::htsjdk::samtools::util::Interval;
use crate::htsjdk::variant::variantcontext::VariantContextComparator;
use crate::testing::{rounds, Random};

/// An answer of 0 for the unknown contig lets `sort_by` panic in some of these rounds.
#[test]
fn an_unknown_contig_does_not_contradict_the_order() {
    let known = ["a", "b", "c"];
    let order = VariantContextComparator::new(known).unwrap();
    for round in 0..rounds(200) {
        let mut random = Random::new(round as u64);
        let count = 2 + random.below(3000);
        let mut places: Vec<_> = (0..count)
            .map(|_| Interval::new(known[random.below(3)], 1 + random.below(500) as i32, 500))
            .collect();
        let middle = random.below(count);
        for at in [&[0][..], &[count - 1], &[middle], &[0, middle]][random.below(4)] {
            places[*at] = Interval::new("x", 7, 7);
        }
        let mut failed = 0;
        places.sort_by(|a, b| order.compareOr(a, b, |_| failed += 1).cmp(&0));
        assert!(failed > 0);
        let rank = |place: &Interval| {
            let contig = known
                .iter()
                .position(|&name| place.getContig() == Some(name));
            contig.map_or((3, 0), |contig| (contig, place.getStart()))
        };
        assert!(places.is_sorted_by_key(rank));
    }
}
