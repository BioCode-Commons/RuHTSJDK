use ruhtsjdk::htsjdk::samtools::{
    util::BufferedLineReader, SAMSequenceDictionaryCodec, ValidationStringency,
};

#[test]
fn reused_writer_preserves_header_attributes_and_resets_on_new_input() {
    let mut codec = SAMSequenceDictionaryCodec::new(Vec::new());
    codec.encodeHeaderLine(true).unwrap();
    let mut reader = BufferedLineReader::fromString(
        "@HD\tVN:1.2\tSO:coordinate\tGO:query\tXX:custom\n@SQ\tSN:chr1\tLN:999\n",
    );
    let dict = codec.decode(&mut reader, None).unwrap();
    codec.encodeHeaderLine(true).unwrap();
    codec.encode(&dict).unwrap();
    codec.encodeHeaderLine(true).unwrap();
    let mut reader = BufferedLineReader::fromString("@SQ\tSN:chr2\tLN:10\n");
    let dict = codec.decode(&mut reader, None).unwrap();
    codec.encode(&dict).unwrap();
    assert_eq!(
        codec.intoWriter().unwrap(),
        concat!(
            "@HD\tVN:1.6\n",
            "@HD\tVN:1.2\tSO:coordinate\tGO:query\tXX:custom\n",
            "@HD\tVN:1.6\tSO:coordinate\tGO:query\tXX:custom\n",
            "@SQ\tSN:chr1\tLN:999\n",
            "@HD\tVN:1.2\tSO:coordinate\tGO:query\tXX:custom\n",
            "@HD\tVN:1.6\n@SQ\tSN:chr2\tLN:10\n"
        )
        .as_bytes()
    );
}

#[test]
fn failed_decode_exposes_only_attributes_read_before_the_error() {
    let mut codec = SAMSequenceDictionaryCodec::new(Vec::new());
    codec
        .setValidationStringency(ValidationStringency::STRICT)
        .unwrap();
    for input in ["@HD\tVN:1.4\tSO:queryname\n@SQ\tSN:bad\n", "@SQ\tSN:bad\n"] {
        let mut reader = BufferedLineReader::fromString(input);
        assert!(codec.decode(&mut reader, None).is_err());
        codec.encodeHeaderLine(true).unwrap();
    }
    assert_eq!(
        codec.intoWriter().unwrap(),
        b"@HD\tVN:1.4\tSO:queryname\n@HD\tVN:1.6\n"
    );
}
