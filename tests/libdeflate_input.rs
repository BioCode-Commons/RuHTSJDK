use ruhtsjdk::htsjdk::samtools::{
    util::zip::{LibdeflateDeflater, LibdeflateInflater},
    SAMRecordBuffer,
};
use std::io::Cursor;
#[test]
fn selected_arrays_share_edits_but_copied_inputs_do_not() {
    for raw in [true, false] {
        for method in 0..3 {
            let mut deflater = LibdeflateDeflater::new(5, raw).unwrap();
            let mut bound = deflater.javaInput();
            let mut output = [0u8; 512];
            let mut a = SAMRecordBuffer::new(b"--abcd--".to_vec());
            let mut heap = Cursor::new(a.clone());
            heap.set_position(2);
            let mut copied = Cursor::new(a.as_slice().to_vec());
            copied.set_position(2);
            match method {
                0 => bound.setInput(a.clone(), 2, 4),
                1 => {
                    bound.setInputBuffer(&mut heap, 6).unwrap();
                    assert_eq!(heap.position(), 6);
                }
                _ => {
                    bound.setInputCopiedBuffer(&mut copied, 6).unwrap();
                    assert_eq!(copied.position(), 6);
                }
            }
            a.edit()[2] = b'x';
            copied.get_mut()[2] = b'x';
            bound.finish();
            assert_eq!(bound.deflate(&mut output[..1]).unwrap(), 0);
            assert!(!bound.finished());
            let written = bound.deflate(&mut output).unwrap();
            assert!(written > 0 && bound.finished());
            bound.setInput(Vec::new(), 0, 0);
            assert!(!bound.finished());
            bound.reset();
            assert_eq!(bound.deflate(&mut output).unwrap(), 0);
            let mut inflater = LibdeflateInflater::new(raw);
            let mut reader = inflater.javaInput();
            reader.setInput(output.to_vec(), 0, written);
            let mut bytes = [0u8; 4];
            assert_eq!(reader.inflate(&mut bytes).unwrap(), 4);
            assert_eq!(&bytes, if method == 2 { b"abcd" } else { b"xbcd" });
            reader.reset();
            assert_eq!(reader.inflate(&mut bytes).unwrap(), 0);
        }
    }
}
#[test]
fn checked_positions_preserve_existing_selection_on_invalid_cursor() {
    let mut deflater = LibdeflateDeflater::new(1, true).unwrap();
    let mut bound = deflater.javaInput();
    bound.setInput(b"ok".to_vec(), 0, 2);
    let mut heap = Cursor::new(SAMRecordBuffer::new(vec![1, 2]));
    heap.set_position(2);
    assert!(bound.setInputBuffer(&mut heap, 1).is_err());
    assert_eq!(heap.position(), 2);
    let mut copied = Cursor::new(vec![3u8, 4]);
    assert!(bound.setInputCopiedBuffer(&mut copied, 3).is_err());
    assert_eq!(copied.position(), 0);
    assert!(bound.deflate(&mut [0; 256]).unwrap() > 0);
}

#[test]
fn inflater_resolves_heap_bytes_on_each_call_and_rejects_bad_ranges() {
    let mut deflater = LibdeflateDeflater::new(5, false).unwrap();
    let mut compressed = vec![0; 256];
    let n = deflater.deflate(b"data", &mut compressed[3..]).unwrap();
    let mut array = SAMRecordBuffer::new(compressed);
    let mut heap = Cursor::new(array.clone());
    heap.set_position(3);
    let mut inflater = LibdeflateInflater::new(false);
    let mut reader = inflater.javaInput();
    let mut result = [0; 4];
    reader.setInputBuffer(&mut heap, 3 + n).unwrap();
    assert_eq!(heap.position(), (3 + n) as u64);
    array.edit()[3] ^= 1;
    assert!(reader.inflate(&mut result).is_err());
    array.edit()[3] ^= 1;
    assert_eq!(reader.inflate(&mut result).unwrap(), 4);
    assert_eq!(&result, b"data");
    reader.setInput(array, usize::MAX, 1);
    assert_eq!(
        reader.inflate(&mut result).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
}
