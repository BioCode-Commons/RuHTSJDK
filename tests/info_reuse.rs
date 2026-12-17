use ruhtsjdk::htsjdk::variant::{
    variantcontext::{
        writer::{VCFWriter, VariantContextWriter},
        VariantAttribute, VariantContextBuilder,
    },
    vcf::{
        VCFCodec, VCFEncoder, VCFHeader, VCFHeaderLineType, VCFHeaderVersion, VCFInfoHeaderLine,
    },
};

fn codec(header: &VCFHeader) -> VCFCodec {
    let mut c = VCFCodec::new();
    c.setVCFHeader(header.clone(), VCFHeaderVersion::VCF4_2)
        .unwrap();
    c
}

#[test]
fn reuse_preserves_position_lazy_genotypes_and_duplicate_keys() {
    let h = VCFHeader::fromMetaDataAndSamples([], vec!["s".into()]).unwrap();
    let mut c = codec(&h);
    let info = format!("X=ignored;Q={};X=A,.,C;F", "T".repeat(64));
    let mut expected = String::new();
    let mut data = Vec::new();
    let mut w = VCFWriter::new(None, &mut data, None, false, false, true, false).unwrap();
    w.setHeader(&h).unwrap();
    let enc = VCFEncoder::new(h, true, false);
    for i in 1..=200 {
        let gt = if i % 2 == 0 { "0/1" } else { "1/1" };
        let line = format!("1\t{i}\t.\tC\tA\t50\tPASS\t{info}\tGT\t{gt}");
        let vc = c.decode(&line).unwrap().unwrap();
        assert_eq!(vc.getEnd(), i);
        assert!(vc.getGenotypes().isLazyWithData());
        assert_eq!(vc.getAttributeAsList("X").len(), 3);
        let mut edit = VariantContextBuilder::fromVariant(&vc);
        let v = if i % 7 == 0 {
            edit.rmAttribute("F").attribute("X", "changed");
            edit.makeOwned().unwrap()
        } else {
            edit.make().unwrap()
        };
        assert!(vc.hasAttribute("F"));
        assert_eq!(vc.getAttributeAsList("X").len(), 3);
        let rendered = enc.encode(&v).unwrap();
        assert!(rendered.ends_with(&format!("\tGT\t{gt}")));
        expected.push_str(&rendered);
        expected.push('\n');
        w.add(v).unwrap();
    }
    w.close().unwrap();
    drop(w);
    assert_eq!(data, expected.as_bytes());
}

#[test]
fn mutations_detach_and_header_changes_invalidate() {
    let h = VCFHeader::fromMetaData([]);
    let mut c = codec(&h);
    let line = format!("1\t7\t.\tC\tA\t.\tPASS\tF=0;X={}", "A".repeat(65));
    let v = c.decode(&line).unwrap().unwrap();
    let mut builder = VariantContextBuilder::fromVariant(&v);
    let mut copy = v.getCommonInfo().clone();
    copy.removeAttribute("F");
    assert!(v.hasAttribute("F"));
    builder.getAttributesMut().unwrap().remove("F");
    assert!(!builder.make().unwrap().hasAttribute("F"));
    builder.getAttributesMut().unwrap().clear();
    assert!(builder.make().unwrap().getAttributes().is_empty());
    let mut b = VariantContextBuilder::fromVariant(&v);
    let mut shared = b.makeShared(true).unwrap();
    shared.putAttribute(&mut b, "F", "new", true).unwrap();
    assert_eq!(
        shared.snapshot().getAttribute("F"),
        Some(&VariantAttribute::from("new"))
    );
    assert_eq!(
        c.decode(&line).unwrap().unwrap().getAttribute("F"),
        Some(&VariantAttribute::from("0"))
    );
    let mut next = VCFHeader::fromMetaData([]);
    next.addMetaDataLine(VCFInfoHeaderLine::new("F", 0, VCFHeaderLineType::Flag, "flag").unwrap());
    c.setVCFHeader(next, VCFHeaderVersion::VCF4_2).unwrap();
    assert!(!c.decode(&line).unwrap().unwrap().hasAttribute("F"));
    assert!(v.hasAttribute("F"));
}

#[test]
fn cache_limits_and_error_positions_match_uncached_records() {
    let h = VCFHeader::fromMetaData([]);
    let mut c = codec(&h);
    let strict = VCFEncoder::new(h.clone(), false, false);
    let enc = VCFEncoder::new(h.clone(), true, false);
    for size in [63, 64, 2048, 2049] {
        for i in 0..260 {
            let keys = format!("Z={:03};B=1;A=", i % 129);
            let info = keys.clone() + &"C".repeat(size - keys.len());
            let line = format!("1\t{}\t.\tC\tA\t50\tPASS\t{info}", i + 1);
            let v = c.decode(&line).unwrap().unwrap();
            let fresh = codec(&h).decode(&line).unwrap().unwrap();
            assert_eq!(enc.encode(&v), enc.encode(&fresh));
            assert_eq!(
                strict.encode(&v).unwrap_err(),
                strict.encode(&fresh).unwrap_err()
            );
        }
    }
    let info = format!("X={};END=bad", "T".repeat(80));
    let line = format!("1\t10\t.\tA\tC\t50\tPASS\t{info}");
    let a = c.decode(&line).unwrap_err();
    let b = c.decode(&line).unwrap_err();
    assert_eq!(a.className(), b.className());
    assert_ne!(a.getMessage(), b.getMessage());
}

#[test]
fn single_sample_matches_first_of_two_including_decode_errors() {
    for gt in ["0/1", "1|1", "0", "0/1/1", "./.", "0/2", "x/0", "-1"] {
        let observe = |second: bool| {
            let mut names = vec!["s".into()];
            let mut line = format!("1\t11\t.\tC\tA\t50\tPASS\t.\tGT:AD:DP:GQ:X\t{gt}:7,8:15:12:Z");
            if second {
                names.push("u".into());
                line.push_str("\t1/1:0,5:5:7:T");
            }
            let h = VCFHeader::fromMetaDataAndSamples([], names).unwrap();
            let v = codec(&h).decode(&line).unwrap().unwrap();
            match v.getGenotype("s") {
                Ok(Some(g)) => Ok((
                    g.getSampleName().unwrap().to_owned(),
                    g.getGenotypeString(),
                    g.getAD().unwrap().to_vec(),
                    g.getDP(),
                    g.getGQ(),
                    g.isPhased(),
                    g.getExtendedAttributes(),
                )),
                Ok(None) => panic!("missing genotype"),
                Err(e) => Err((e.className().to_owned(), e.getMessage().map(str::to_owned))),
            }
        };
        let one = observe(false);
        assert_eq!(one, observe(true));
        assert_eq!(one.is_err(), matches!(gt, "0/2" | "x/0" | "-1"));
    }
}

#[test]
fn long_run_of_misses_then_repeated_and_invalid_records() {
    let h = VCFHeader::fromMetaData([]);
    let mut c = codec(&h);
    let padding = "G".repeat(100);
    for i in 1..=4500 {
        let value = if i < 200 { i } else { 42 };
        let text = format!("1\t{i}\t.\tC\tA\t.\tPASS\tK={padding};X={value}");
        let vc = c.decode(&text).unwrap().unwrap();
        assert_eq!(vc.getAttributeAsInt("X", -1).unwrap(), value);
        assert_eq!(vc.getStart(), i);
    }
    assert!(c
        .decode(&format!("1\t4501\t.\tC\tA\t.\tPASS\tK={padding};X=4 2"))
        .is_err());
}
