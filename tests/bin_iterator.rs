use ruhtsjdk::htsjdk::samtools::{
    util::IteratorError, Bin, BinIteratorError, BinList, BinningIndexContentBinList, CandidateBins,
    Chunk,
};

fn exhausted(error: BinIteratorError) {
    assert_eq!(error.className(), "java.util.NoSuchElementException");
    assert_eq!(
        error.getMessage(),
        Some("This BinIterator is currently empty")
    );
    assert_eq!(error.to_string(), "This BinIterator is currently empty");
    let exception = ruhtsjdk::throwable::throwable(&error).unwrap();
    assert_eq!(exception.className(), error.className());
    assert_eq!(exception.getMessage().as_deref(), error.getMessage());
}

fn rejected(result: Result<(), IteratorError>) {
    let error = result.unwrap_err();
    assert_eq!(error.className(), "java.lang.UnsupportedOperationException");
    assert_eq!(
        error.getMessage(),
        Some("Unable to remove from a bin iterator")
    );
}

#[test]
fn candidate_bits_can_mix_both_next_methods() {
    let selected = CandidateBins::fromBinNumbers([7, 0, 64, 7, 65, 4681]).unwrap();
    let list = BinList::new(9, selected);
    let mut it = list.iterator();
    rejected(it.remove());
    for (i, n) in [0, 7, 64, 65, 4681].into_iter().enumerate() {
        assert!(it.hasNext());
        assert!(it.hasNext());
        let b = if i % 2 == 0 {
            it.nextOrError().unwrap()
        } else {
            it.next().unwrap()
        };
        assert_eq!(b.getBinNumber(), n);
        assert_eq!(b.getReferenceSequence(), 9);
        assert!(!b.containsChunks());
        rejected(it.remove());
    }
    assert!(!it.hasNext());
    assert!(it.next().is_none());
    for _ in 0..2 {
        exhausted(it.nextOrError().unwrap_err());
    }
    rejected(it.remove());
    assert_eq!((&list).into_iter().count(), 5);
}

#[test]
fn sparse_lookup_borrows_the_stored_bins_and_ignores_the_declared_count() {
    let mut a = Bin::new(2, 18);
    a.addInitialChunk(Chunk::new(3, 7));
    let slots = vec![None, Some(a), None, None, Some(Bin::new(2, 42)), None];
    let list = BinningIndexContentBinList::new(slots, 0);
    let mut it = list.iterator();
    rejected(it.remove());
    assert_eq!(it.size_hint(), (0, Some(6)));
    assert!(it.hasNext());
    assert!(it.hasNext());
    let first = it.nextOrError().unwrap();
    assert!(std::ptr::eq(first, list.getBin(1).unwrap().unwrap()));
    assert_eq!(first.getChunkList(), &[Chunk::new(3, 7)]);
    rejected(it.remove());
    assert_eq!(it.next().unwrap().getBinNumber(), 42);
    assert!(!it.hasNext());
    assert!(!it.hasNext());
    assert!(it.next().is_none());
    exhausted(it.nextOrError().unwrap_err());
    rejected(it.remove());
    assert_eq!((&list).into_iter().count(), 2);
}

#[test]
fn empty_and_all_holes_always_reject_remove() {
    let list = BinList::new(-1, CandidateBins::fromBinNumbers([]).unwrap());
    let mut it = list.iterator();
    assert!(!it.hasNext());
    rejected(it.remove());
    exhausted(it.nextOrError().unwrap_err());
    for n in [0, 1, 100] {
        let sparse = BinningIndexContentBinList::new(vec![None; n], 1);
        let mut it = sparse.iterator();
        rejected(it.remove());
        assert!(!it.hasNext());
        assert!(it.next().is_none());
        exhausted(it.nextOrError().unwrap_err());
        exhausted(it.nextOrError().unwrap_err());
        rejected(it.remove());
    }
}
