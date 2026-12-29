use ruhtsjdk::htsjdk::samtools::SAMRecordBuffer;
use ruhtsjdk::htsjdk::variant::variantcontext::{Allele, SimpleAllele};

#[test]
fn factory_copies_input_but_allele_copy_shares_live_bases() {
    let mut input = *b"tc";
    let original = Allele::create(&input[..], true).unwrap();
    let copy = Allele::createFromAllele(&original, true).unwrap();
    input[0] = b'A';
    assert_eq!(original.getBases(), b"TC");
    assert_eq!(&input, b"Ac");
    assert!(original.isReference() && !copy.isReference());
    let hash = original.hashCode();
    let snapshot = original.getBases();
    let mut retained = original.getBasesBuffer();
    retained.edit()[0] = b'G';
    assert_eq!(snapshot, b"TC");
    assert_eq!(copy.getBases(), b"GC");
    assert_ne!(original.hashCode(), hash);
    copy.getDisplayBasesBuffer().edit()[1] = b'A';
    assert_eq!(original.getBases(), b"GA");
    assert_eq!(retained.as_slice(), b"GA");
}

#[test]
fn byte_constructor_keeps_its_input_and_revalidates_after_edits() {
    let mut bytes = SAMRecordBuffer::new(b"ac".to_vec());
    let a = SimpleAllele::fromSharedBases(bytes.clone(), false).unwrap();
    assert_eq!(bytes.as_slice(), b"AC");
    bytes.edit()[1] = b'g';
    let b = Allele::createFromAllele(&a, false).unwrap();
    assert_eq!(bytes.as_slice(), b"AG");
    b.getBasesBuffer().edit()[1] = b'x';
    let err = Allele::createFromAllele(&a, true).unwrap_err();
    assert_eq!(err.getMessage(), "Unexpected base in allele bases 'AX'");
    assert_eq!(bytes.as_slice(), b"AX");
    assert_eq!(a.getBases(), b"AX");
}

#[test]
fn symbols_and_no_call_keep_their_distinct_display_and_copy_rules() {
    let a = Allele::createAlternate("<DEL>").unwrap();
    let b = SimpleAllele::fromAllele(&a, false);
    a.getDisplayBasesBuffer().edit()[1] = b'X';
    assert_eq!(b.getDisplayString(), "<XEL>");
    assert!(a.getBasesBuffer().as_slice().is_empty());
    for x in [a, Allele::NO_CALL] {
        assert_eq!(
            Allele::createFromAllele(&x, false)
                .unwrap_err()
                .getMessage(),
            "Null alleles are not supported"
        );
    }
}

#[test]
fn single_base_factories_use_independent_reference_and_alternate_arrays() {
    let x = Allele::create("A", true).unwrap();
    let y = Allele::createFromAllele(&x, true).unwrap();
    let mut buf = y.getBasesBuffer();
    buf.edit()[0] = b'C';
    let observed = (
        Allele::create("a", true).unwrap().getBaseString(),
        Allele::create("a", false).unwrap().getBaseString(),
    );
    buf.edit()[0] = b'A';
    assert_eq!(observed, ("C".to_owned(), "A".to_owned()));
}

#[test]
fn a_symbolic_constant_shares_its_display_array_only_with_its_aliases() {
    let copy = Allele::createAlternate("<DUP>").unwrap();
    let mut handle = Allele::SV_SIMPLE_DUP.getDisplayBasesBuffer();
    handle.edit()[1] = b'X';
    let observed = (
        Allele::SV_SIMPLE_DUP.toString(),
        copy.toString(),
        Allele::SV_SIMPLE_DUP.length(),
        Allele::SV_SIMPLE_DUP.getBasesBuffer().as_slice().len(),
    );
    handle.edit()[1] = b'D';
    assert_eq!(observed, ("<XUP>".into(), "<DUP>".into(), 0, 0));
}

#[test]
fn overlapping_edits_merge_and_repeated_reads_reuse_snapshots() {
    let a = Allele::create("ACGT", true).unwrap();
    let copy = Allele::createFromAllele(&a, true).unwrap();
    let mut first = a.getBasesBuffer();
    let mut second = copy.getDisplayBasesBuffer();
    let mut x = first.edit();
    let mut y = second.edit();
    x[0] = b'X';
    y[1] = b'Y';
    drop(x);
    drop(y);
    let snapshot = a.getBases();
    assert_eq!(snapshot, b"XYGT");
    for _ in 0..100 {
        first.edit()[0] = b'A';
        assert_eq!(a.getBases(), b"AYGT");
        second.edit()[0] = b'X';
        assert!(std::ptr::eq(snapshot, copy.getBases()));
    }
}

#[test]
fn threads_can_edit_different_bytes_at_the_same_time() {
    let a = Allele::create("AA", false).unwrap();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for i in 0..2 {
            let mut handle = a.getBasesBuffer();
            let ready = &barrier;
            scope.spawn(move || {
                let mut edit = handle.edit();
                edit[i] = b'G';
                ready.wait();
            });
        }
    });
    assert_eq!(a.getBases(), b"GG");
}
