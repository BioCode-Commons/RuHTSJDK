use ruhtsjdk::htsjdk::samtools::{
    DuplicateSet, SAMFileHeader, SAMRecord, SAMRecordDuplicateComparator,
};
use std::sync::Arc;

fn read(name: &str, start: i32) -> SAMRecord {
    let mut r = SAMRecord::new(Arc::new(SAMFileHeader::new()));
    r.setReadName(name);
    r.setCigarString("10M");
    r.setAlignmentStart(start);
    r
}

#[test]
fn comparison_reuses_coordinates_and_moves_sorted_records() {
    let cmp = SAMRecordDuplicateComparator::new();
    let a = read("a", 4);
    let b = read("b", 9);
    for _ in 0..3 {
        assert_eq!(cmp.duplicateSetCompare(&a, &b).unwrap(), -5);
        assert_eq!(cmp.duplicateSetCompare(&b, &a).unwrap(), 5);
    }
    let mut set = DuplicateSet::new();
    for name in ["b", "a", "c"] {
        assert_eq!(set.add(read(name, 4)).unwrap(), 0);
    }
    let records = set.intoRecords().unwrap();
    let observed: Vec<_> = records
        .iter()
        .map(|r| (r.getReadName().unwrap(), r.getFlags()))
        .collect();
    assert_eq!(observed, [("a", 0), ("b", 1024), ("c", 1024)]);
}

#[test]
fn missing_mate_leaves_the_completed_prefix_cached() {
    let cmp = SAMRecordDuplicateComparator::new();
    let mut a = read("a", 4);
    a.setFlags(1);
    let b = read("b", 9);
    assert!(cmp
        .duplicateSetCompare(&a, &b)
        .unwrap_err()
        .to_string()
        .contains("Mate CIGAR"));
    // Coordinates differ before a mate value would be needed.
    assert_eq!(cmp.duplicateSetCompare(&a, &b).unwrap(), -5);
    assert!(cmp
        .duplicateSetCompare(&a, &a)
        .unwrap_err()
        .to_string()
        .contains("getTransientAttribute"));
}

#[test]
fn empty_and_singleton_sets_use_the_same_flag_policy() {
    assert!(DuplicateSet::new().intoRecords().unwrap().is_empty());
    for update in [true, false] {
        let mut set = DuplicateSet::withDuplicateFlag(update);
        let mut r = read("only", 5);
        r.setDuplicateReadFlag(true);
        assert_eq!(set.add(r).unwrap(), 0);
        let rows = set.intoRecords().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].getDuplicateReadFlag(), !update);
    }
}

#[test]
fn failed_read_coordinate_does_not_evaluate_the_next_record() {
    let cmp = SAMRecordDuplicateComparator::new();
    let mut first = read("first", 1);
    first.setCigarString("1?");
    let mut second = read("second", 2);
    second.setFlags(1);
    let error = cmp.duplicateSetCompare(&first, &second).unwrap_err();
    assert!(!error.to_string().contains("Mate CIGAR"));
    // The cached library ID suppresses retry of the broken CIGAR. Only
    // after preparing both records will a missing coordinate be requested.
    let error = cmp.duplicateSetCompare(&first, &second).unwrap_err();
    assert!(error.to_string().contains("Mate CIGAR"));
    let error = cmp.duplicateSetCompare(&first, &second).unwrap_err();
    assert!(error.to_string().contains("getTransientAttribute"));
}

#[test]
fn cached_mate_coordinate_breaks_ties_after_the_read_strand() {
    use ruhtsjdk::htsjdk::samtools::{SAMRecordComparator, SAMTagValue};
    let cmp = SAMRecordDuplicateComparator::new();
    let pair = |name, position| {
        let mut r = read(name, 1);
        r.setFlags(1);
        r.setMateAlignmentStart(position);
        r.setAttribute("MC", SAMTagValue::String("2S8M".into()))
            .unwrap();
        r
    };
    let a = pair("a", 50);
    let mut b = pair("b", 55);
    assert_eq!(cmp.fileOrderCompare(&a, &b).unwrap(), -5);
    b.setMateAlignmentStart(60);
    assert_eq!(cmp.duplicateSetCompare(&a, &b).unwrap(), -5);
}
