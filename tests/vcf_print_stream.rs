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
