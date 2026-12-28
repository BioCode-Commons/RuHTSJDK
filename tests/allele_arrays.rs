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
