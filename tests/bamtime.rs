use ruhtsjdk::htsjdk::samtools::{
    util::{AsciiWriter, JavaComparable, SamLocusIterator, SortingCollectionCodec},
    BAMRecordCodec, SAMFileHeader, SAMRecord, SAMRecordDuplicateComparator,
    SAMRecordQueryNameComparator, SAMTagValue, SAMUtils, SamInputResource, SamReaderFactory,
};
use std::{
    io::{self, Write},
    sync::Arc,
};

#[test]
fn names_match_original_including_length_and_non_ascii_differences() {
    for n in [0, 1, 7, 8, 9, 15, 16, 255] {
        let name = "a".repeat(n);
        for a in ["", "xx", "Ω", "🌊1", "12"] {
            for b in ["", "x", "Ωa", "🌊2", "20"] {
                let (a, b) = (format!("{name}{a}"), format!("{name}{b}"));
                assert_eq!(
                    SAMRecordQueryNameComparator::compareReadNames(&a, &b),
                    a.javaCompareTo(&b)
                );
            }
        }
    }
}

fn read(start: i32) -> SAMRecord {
    let mut r = SAMRecord::new(Arc::new(SAMFileHeader::new()));
    r.setReadName("q");
    r.setCigarString("2M");
    r.setReadString("GT");
    r.setAlignmentStart(start);
    r
}

#[test]
fn private_key_shares_only_existing_transient_state() {
    let cmp = SAMRecordDuplicateComparator::new();
    let a = read(5);
    let b = read(7);
    let mut before = a.clone();
    a.setTransientAttribute(7u32, Some(Arc::new(88u8)));
    let mut shared = a.clone();
    assert_eq!(cmp.duplicateSetCompare(&a, &b).unwrap(), -2);
    before.setAlignmentStart(12);
    shared.setAlignmentStart(10);
    assert_eq!(cmp.duplicateSetCompare(&before, &b).unwrap(), 5);
    assert_eq!(cmp.duplicateSetCompare(&shared, &b).unwrap(), -2);
    assert_eq!(
        *shared
            .removeTransientAttribute(7u32)
            .unwrap()
            .downcast_ref::<u8>()
            .unwrap(),
        88
    );
    assert!(a.getTransientAttribute(7u32).is_none());
    assert_eq!(cmp.duplicateSetCompare(&shared, &b).unwrap(), -2);
}

#[test]
fn spill_scalar_and_array_records_and_malformed_suffix() {
    for array in [true, false] {
        let mut codec = BAMRecordCodec::new(None);
        let mut r = read(1);
        r.setAttribute("RX", SAMTagValue::String("ACTG".into()))
            .unwrap();
        r.setAttribute("BQ", SAMTagValue::String("!###".into()))
            .unwrap();
        r.setAttribute("ZZ", SAMTagValue::String("not projected".into()))
            .unwrap();
        if array {
            r.setAttribute("ZA", SAMTagValue::from(vec![1i32, -1]))
                .unwrap();
        }
        let mut data = Vec::new();
        SortingCollectionCodec::encode(&mut codec, &r, &mut data).unwrap();
        let mut decoded = SortingCollectionCodec::decode(&mut codec, &mut data.as_slice())
            .unwrap()
            .unwrap();
        assert_eq!(decoded.getStringAttribute("BQ").unwrap(), Some("!###"));
        assert_eq!(decoded.getAttributes().unwrap(), r.getAttributes().unwrap());
        let mut again = Vec::new();
        codec.encodeTo(&mut decoded, &mut again).unwrap();
        assert_eq!(data, again);
        // Remove the NUL from the last Z tag, without truncating the frame.
        *data.last_mut().unwrap() = b'z';
        let old = codec
            .decodeFrom(data.as_slice())
            .unwrap()
            .unwrap()
            .intoSAMRecord()
            .unwrap_err();
        let new = SortingCollectionCodec::decode(&mut codec, &mut data.as_slice()).unwrap_err();
        assert_eq!(old.to_string(), new.to_string());
    }
}

#[test]
fn uncovered_and_overlapping_loci_do_not_advance_the_next_read() {
    let data = b"@HD\tVN:1.6\tSO:coordinate\n@SQ\tSN:c\tLN:9\na\t0\tc\t2\t35\t3M\t*\t0\t0\tACT\tIII\nb\t0\tc\t4\t35\t1M\t*\t0\t0\tA\tI\nc\t0\tc\t7\t35\t2M\t*\t0\t0\tCT\tII\n";
    for emit in [true, false] {
        let mut reader = SamReaderFactory::makeDefault()
            .openResource(SamInputResource::ofInputStream(&data[..]))
            .unwrap();
        let mut it = SamLocusIterator::new(&mut reader).unwrap();
        it.setEmitUncoveredLoci(emit).unwrap();
        let mut observed = Vec::new();
        while it.hasNext().unwrap() {
            assert!(it.hasNext().unwrap());
            let l = it.nextLocus().unwrap().unwrap();
            observed.push((l.getPosition(), l.size()));
        }
        let mut expected = vec![
            (1, 0),
            (2, 1),
            (3, 1),
            (4, 2),
            (5, 0),
            (6, 0),
            (7, 1),
            (8, 1),
            (9, 0),
        ];
        expected.retain(|&(_, n)| emit || n != 0);
        assert_eq!(observed, expected);
    }
}

#[test]
fn fastq_range_and_invalid_suffix() {
    let text: String = (33..=126u8).map(char::from).collect();
    assert_eq!(
        SAMUtils::fastqToPhred(text.as_str()).unwrap().unwrap(),
        (0..94u8).collect::<Vec<_>>()
    );
    for s in ["! ", "~\u{7f}", "xxΩ", "!!🌊"] {
        assert!(SAMUtils::fastqToPhred(s).is_err());
    }
}

#[test]
fn ascii_boundaries_and_partial_writes() {
    const N: usize = 128 * 1024;
    #[derive(Default)]
    struct Short(Vec<u8>, usize);
    impl Write for Short {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.1 += 1;
            if self.1 == 2 {
                return Err(io::Error::other("interrupted drain"));
            }
            let n = if self.1 == 1 { 13 } else { b.len() };
            self.0.extend_from_slice(&b[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut sink = Short::default();
    {
        let mut w = AsciiWriter::new(&mut sink);
        w.writeString("Ω").unwrap();
        assert!(w.writeString(&"a".repeat(N + 3)).is_err());
        w.writeString("").unwrap();
        w.writeString(&"b".repeat(2 * N + 7)).unwrap();
        w.close().unwrap();
        assert!(w.writeString("").is_err());
    }
    assert_eq!(sink.0.len(), 3 * N + 7);
    assert_eq!(sink.0[0], 0xa9);
    assert!(sink.0[1..N].iter().all(|&v| v == b'a'));
    assert!(sink.0[N..].iter().all(|&v| v == b'b'));
}
