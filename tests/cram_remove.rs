use ruhtsjdk::htsjdk::samtools::{
    cram::r#ref::ReferenceSource,
    seekablestream::SeekableMemoryStream,
    util::{CloseableIterator, IteratorError},
    BAMFileSpan, CRAMFileReader, CRAMFileWriter, SAMFileHeader, ValidationStringency,
};
use std::sync::Arc;

fn assert_removal(error: IteratorError, message: &str) {
    assert_eq!(error.className(), "java.lang.RuntimeException");
    assert_eq!(error.getMessage(), Some(message));
    assert_eq!(error.to_string(), message);
}

#[test]
fn cram_iterators_reject_removal_with_the_original_runtime_exception() {
    let mut data = Vec::new();
    let header = Arc::new(SAMFileHeader::new());
    let mut reference = ReferenceSource::new(None);
    CRAMFileWriter::new(&mut data, &mut reference, &header, None)
        .unwrap()
        .close()
        .unwrap();
    let input = SeekableMemoryStream::new(data, None);
    let mut reader =
        CRAMFileReader::fromSeekable(input, None, &mut reference, ValidationStringency::STRICT)
            .unwrap();
    let raw = "Removal of records not implemented.";
    let mut stream = reader.getIterator().unwrap();
    assert_removal(stream.remove().unwrap_err(), raw);
    assert_removal(CloseableIterator::remove(&mut stream).unwrap_err(), raw);
    let span = reader.getFilePointerSpanningReads();
    assert_removal(reader.iterator(&span).unwrap().remove().unwrap_err(), raw);
    let mut empty = reader.iterator(&BAMFileSpan::new()).unwrap();
    assert_removal(empty.remove().unwrap_err(), "Remove not supported.");
    assert!(empty.next().is_none());
    let mut interval = reader.createIndexIterator(&[], false, &[]).unwrap();
    assert_removal(
        CloseableIterator::remove(&mut interval).unwrap_err(),
        "Method \"remove\" not implemented for CRAMIntervalIterator.",
    );
    assert!(interval.next().is_none());
}

#[test]
fn default_iterator_removal_keeps_the_unsupported_subclass() {
    struct Empty;
    impl Iterator for Empty {
        type Item = ();
        fn next(&mut self) -> Option<()> {
            None
        }
    }
    impl CloseableIterator for Empty {
        fn hasNext(&mut self) -> bool {
            false
        }
        fn close(&mut self) {}
    }
    let error = Empty.remove().unwrap_err();
    assert_eq!(error.className(), "java.lang.UnsupportedOperationException");
    assert_eq!(error.getMessage(), Some("remove"));
}
