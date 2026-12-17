use ruhtsjdk::htsjdk::variant::{
    variantcontext::VariantContextBuilder,
    vcf::{VCFCodec, VCFEncoder, VCFHeader, VCFHeaderVersion},
};

#[test]
fn owned_context_keeps_lazy_samples_and_info_text() {
    let header = VCFHeader::fromMetaDataAndSamples([], vec!["s".into()]).unwrap();
    let mut codec = VCFCodec::new();
    codec
        .setVCFHeader(header.clone(), VCFHeaderVersion::VCF4_2)
        .unwrap();
    let encoder = VCFEncoder::new(header.clone(), true, false);
    let strict = VCFEncoder::new(header, false, false);
    for (info, expected) in [
        ("Z=10,.,9;A=word;F", "A=word;F;Z=10,.,9"),
        ("X=old;X=new", "X=new"),
        ("X=.", "X=."),
        (".", "."),
    ] {
        let line = format!("1\t20\t.\tC\tA\t.\tPASS\t{info}\tGT:DP\t0/1:7");
        let vc = codec.decode(&line).unwrap().unwrap();
        let copy = VariantContextBuilder::fromVariant(&vc).make().unwrap();
        let owned = VariantContextBuilder::fromVariant(&vc).makeOwned().unwrap();
        assert!(owned.getGenotypes().isLazyWithData());
        let encoded = encoder.encode(&owned).unwrap();
        assert_eq!(encoded, encoder.encode(&copy).unwrap());
        assert_eq!(
            encoded,
            format!("1\t20\t.\tC\tA\t.\tPASS\t{expected}\tGT:DP\t0/1:7")
        );
        assert!(owned.getGenotypes().isLazyWithData());
        if info != "." {
            let a = strict.encode(&owned).unwrap_err();
            let b = strict.encode(&copy).unwrap_err();
            assert_eq!(
                (a.className(), a.getMessage()),
                (b.className(), b.getMessage())
            );
        }
        let mut bad = VariantContextBuilder::fromVariant(&vc);
        bad.id("");
        let first = bad.make().err().unwrap();
        let second = bad.makeOwned().err().unwrap();
        assert_eq!(first.to_string(), second.to_string());
    }
}

#[test]
fn info_reservation_does_not_limit_input_or_change_error_order() {
    let header = VCFHeader::fromMetaData([]);
    let mut codec = VCFCodec::new();
    codec
        .setVCFHeader(header.clone(), VCFHeaderVersion::VCF4_2)
        .unwrap();
    let encoder = VCFEncoder::new(header.clone(), true, false);
    let strict = VCFEncoder::new(header, false, false);
    let prefix = "1\t7\t.\tA\tG\t.\tPASS\t";
    assert!(codec.decode(prefix).is_err());
    for count in [1, 62, 63, 64, 65, 66, 150] {
        let mut fields: Vec<_> = (0..count).map(|n| format!("K{n:03}=value{n}")).collect();
        let expected = format!("{prefix}{}", fields.join(";"));
        fields.reverse();
        let line = format!("{prefix}{}", fields.join(";"));
        let vc = codec.decode(&line).unwrap().unwrap();
        assert_eq!(encoder.encode(&vc).unwrap(), expected);
        let copied = VariantContextBuilder::fromVariant(&vc).make().unwrap();
        let owned = VariantContextBuilder::fromVariant(&vc).makeOwned().unwrap();
        assert_eq!(encoder.encode(&owned).unwrap(), expected);
        let a = strict.encode(&copied).unwrap_err();
        let b = strict.encode(&owned).unwrap_err();
        assert_eq!(
            (a.className(), a.getMessage()),
            (b.className(), b.getMessage())
        );
    }
}

#[test]
fn flag_and_list_values_use_the_header_and_the_normal_formatter() {
    use ruhtsjdk::htsjdk::variant::{
        variantcontext::{GenotypesContext, VariantAttribute as Value},
        vcf::{VCFHeaderLineType, VCFInfoHeaderLine},
    };
    let mut header = VCFHeader::fromMetaData([]);
    header
        .addMetaDataLine(VCFInfoHeaderLine::new("F", 0, VCFHeaderLineType::Flag, "flag").unwrap());
    let mut codec = VCFCodec::new();
    codec
        .setVCFHeader(header.clone(), VCFHeaderVersion::VCF4_2)
        .unwrap();
    let encoder = VCFEncoder::new(header, true, false);
    let prefix = "1\t7\t.\tA\tG\t.\tPASS\t";
    for (info, expected) in [("F=0", "."), ("F=1", "F"), ("F", "F"), ("X=", "X=.")] {
        let vc = codec.decode(&format!("{prefix}{info}")).unwrap().unwrap();
        assert_eq!(encoder.encode(&vc).unwrap(), format!("{prefix}{expected}"));
        let mut builder = VariantContextBuilder::fromVariant(&vc);
        builder.genotypesNoValidation(GenotypesContext::create());
        let shared = builder.copy().makeOwned().unwrap();
        assert!(!shared.getGenotypes().isMutable());
        assert!(builder.getGenotypes().unwrap().isMutable());
        let owned = builder.makeOwned().unwrap();
        assert!(!owned.getGenotypes().isMutable());
    }
    let list = Value::List(vec![
        Value::String("a".into()),
        Value::String("b".into()),
        Value::Boolean(false),
        Value::Null,
    ]);
    assert_eq!(
        VCFEncoder::formatVCFField(&list).unwrap().as_deref(),
        Some("a,b,null,.")
    );
    assert!(VCFEncoder::formatVCFField(&Value::List(vec![Value::Boolean(false)])).is_err());
}
