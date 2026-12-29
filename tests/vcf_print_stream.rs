use ruhtsjdk::htsjdk::variant::vcf::{VCFHeader, VCFRecordCodec};
use std::io::{self, Write};

#[derive(Default)]
struct Fault {
    calls: Vec<usize>,
    bytes: Vec<u8>,
}
impl Write for Fault {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.calls.push(b.len());
        if self.calls.len() == 1 {
            return Err(io::Error::other("sink failure"));
        }
        self.bytes.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn compatibility_handles_sink_failure_and_rebinding() {
    let mut codec = VCFRecordCodec::new(VCFHeader::new()).unwrap();
    let line = "1\t17\t.\tA\tG\t.\tPASS\t.\n";
    let row = codec.decodeRecord(&mut line.as_bytes()).unwrap().unwrap();
    let mut first = Fault::default();
    let mut second = Vec::new();
    {
        let mut sink = codec.javaOutput();
        let e = sink.encode(&row).unwrap_err();
        assert_eq!(e.className(), "java.lang.NullPointerException");
        sink.setOutputStream(&mut first);
        sink.encode(&row).unwrap();
        assert!(sink.hadOutputError());
        sink.encode(&row).unwrap();
        assert!(sink.hadOutputError());
        sink.setOutputStream(&mut second);
        assert!(!sink.hadOutputError());
        sink.encode(&row).unwrap();
    }
    assert_eq!(first.bytes, line.as_bytes());
    assert_eq!(second, line.as_bytes());
    assert!(codec.encodeRecord(&row, &mut Fault::default()).is_err());
}

#[test]
fn writes_continue_after_a_failed_full_utf8_buffer() {
    let mut codec = VCFRecordCodec::withMissingFields(VCFHeader::new(), true).unwrap();
    let line = format!("1\t17\t.\tA\tG\t.\tPASS\tXY={}🙂\n", "a".repeat(8170));
    let row = codec.decodeRecord(&mut line.as_bytes()).unwrap().unwrap();
    let mut out = Fault::default();
    let mut sink = codec.javaOutput();
    sink.setOutputStream(&mut out);
    sink.encode(&row).unwrap();
    assert!(sink.hadOutputError());
    assert_eq!(out.calls, [8191, 5]);
    assert_eq!(out.bytes, "🙂\n".as_bytes());
}

#[test]
fn validation_precedes_println_and_does_not_set_the_stream_error_flag() {
    let mut codec = VCFRecordCodec::new(VCFHeader::new()).unwrap();
    let line = "1\t17\t.\tA\tG\t.\tPASS\tXY=a\n";
    let row = codec.decodeRecord(&mut line.as_bytes()).unwrap().unwrap();
    let mut out = Fault::default();
    let mut sink = codec.javaOutput();
    let err = sink.encode(&row).unwrap_err();
    assert_eq!(err.className(), "java.lang.IllegalStateException");
    sink.setOutputStream(&mut out);
    assert_eq!(sink.encode(&row).unwrap_err(), err);
    assert!(!sink.hadOutputError());
    assert!(out.calls.is_empty());
}

#[test]
fn direct_encoder_reports_an_append_failure_before_later_validation() {
    use ruhtsjdk::htsjdk::variant::vcf::VCFEncoder;
    use std::fmt;

    struct Broken;
    impl fmt::Write for Broken {
        fn write_str(&mut self, _: &str) -> fmt::Result {
            Err(fmt::Error)
        }
    }

    let mut codec = VCFRecordCodec::new(VCFHeader::new()).unwrap();
    let line = "1\t17\t.\tA\tG\t.\tPASS\tXY=a\n";
    let row = codec.decodeRecord(&mut line.as_bytes()).unwrap().unwrap();
    let encoder = VCFEncoder::new(VCFHeader::new(), false, false);
    let err = encoder.write(&mut Broken, &row).unwrap_err();
    assert_eq!(err.className(), "java.io.IOException");
}

#[test]
fn decoded_integer_columns_keep_missing_values_and_cap_genotype_quality() {
    let samples = ["A", "B", "C", "D"].map(String::from).to_vec();
    let header = VCFHeader::fromMetaDataAndSamples([], samples).unwrap();
    let mut codec = VCFRecordCodec::withMissingFields(header, true).unwrap();
    let input = "1\t17\t.\tAT\tG\t.\tPASS\t.\tGT:DP:GQ:AD\t0/1:100:101:9,10\t0/0:-1:-1:0,99\t1/1:-2:98:100,200\t0/1:0:.:.\n";
    let row = codec.decodeRecord(&mut input.as_bytes()).unwrap().unwrap();
    row.getGenotypes().decode().unwrap();
    let mut out = Vec::new();
    let mut sink = codec.javaOutput();
    sink.setOutputStream(&mut out);
    sink.encode(&row).unwrap();
    assert_eq!(out, b"1\t17\t.\tAT\tG\t.\tPASS\t.\tGT:AD:DP:GQ\t0/1:9,10:100:99\t0/0:0,99\t1/1:100,200:-2:98\t0/1:.:0\n");
}
