use ruhtsjdk::htsjdk::{
    samtools::util::{
        AsyncBlockCompressedInputStream, BlockCompressedInputStream, BlockCompressedOutputStream,
        BlockCompressedStreamConstants,
    },
    tribble::{FeatureReader, TabixFeatureReader},
    variant::vcf::VCFCodec,
};
use std::{
    fs,
    io::{self, Cursor, Read, Write},
};

const EMPTY: &[u8] = &BlockCompressedStreamConstants::EMPTY_GZIP_BLOCK;

#[test]
fn a_source_error_after_an_empty_member_is_not_a_short_header() {
    struct Fault;
    impl Read for Fault {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "header read failed",
            ))
        }
    }
    fn check(mut stream: impl Read) {
        let error = stream.read(&mut [0; 1]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(error.to_string(), "header read failed");
    }
    for n in [0, 1, 17] {
        let input = || Cursor::new([EMPTY, &EMPTY[..n]].concat()).chain(Fault);
        check(BlockCompressedInputStream::new(input()).withTextReads());
        check(AsyncBlockCompressedInputStream::new(input()).withTextReads());
    }
}

fn compressed(data: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut writer = BlockCompressedOutputStream::new(&mut out, None).unwrap();
    writer.write_all(data).unwrap();
    writer.close().unwrap();
    drop(writer);
    out
}

#[test]
fn tabix_reads_a_vcf_header_across_empty_members() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("split-vcf-{}", std::process::id()));
    fs::create_dir(&dir)?;
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("split.vcf.gz"));
            let _ = fs::remove_file(self.0.join("split.vcf.gz.tbi"));
            let _ = fs::remove_dir(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let path = dir.join("split.vcf.gz");
    let index = dir.join("split.vcf.gz.tbi");
    let mut data = compressed(b"##fileformat=VCFv4.2\n");
    data.extend(EMPTY.repeat(2));
    let header = b"#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\n";
    let start = ((data.len() as i64) << 16) + header.len() as i64;
    data.extend(compressed(
        &[&header[..], b"1\t1\t.\tA\tG\t.\t.\t.\n"].concat(),
    ));
    let end = ((data.len() - EMPTY.len()) as i64) << 16;
    fs::write(&path, data)?;
    let mut tbi = b"TBI\x01".to_vec();
    for field in [1_i32, 2, 1, 2, 0, 35, 0, 2] {
        tbi.extend(field.to_le_bytes());
    }
    tbi.extend(b"1\0");
    for field in [1_i32, 4681, 1] {
        tbi.extend(field.to_le_bytes());
    }
    tbi.extend(start.to_le_bytes());
    tbi.extend(end.to_le_bytes());
    tbi.extend(1_i32.to_le_bytes());
    tbi.extend(start.to_le_bytes());
    fs::write(&index, compressed(&tbi))?;
    let mut reader =
        TabixFeatureReader::withIndex(path.to_str().unwrap(), index.to_str(), VCFCodec::new())?;
    assert!(reader.getHeader().is_some());
    assert_eq!(reader.iterator()?.collect::<io::Result<Vec<_>>>()?.len(), 1);
    reader.close()
}
