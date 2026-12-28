//! Run in an isolated test process because these are process-wide defaults.
use flate2::Decompress;
use ruhtsjdk::htsjdk::samtools::{
    util::{zip::InflaterFactory, BlockCompressedOutputStream, BlockGunzipper},
    SamInputResource, SamReader, SamReaderFactory, ValidationStringency,
};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static FACTORY_USED: AtomicUsize = AtomicUsize::new(0);

fn tagged<const ID: usize>(raw: bool) -> Decompress {
    FACTORY_USED.store(ID, Relaxed);
    Decompress::new(!raw)
}

fn select<const ID: usize>() {
    BlockGunzipper::setDefaultInflaterFactory(InflaterFactory::withFactory(tagged::<ID>)).unwrap();
}

#[test]
fn default_factory_copies_its_inflater_until_reset() {
    let mut bam = Vec::new();
    {
        let mut out = BlockCompressedOutputStream::new(&mut bam, None).unwrap();
        out.write(b"BAM\x01\0\0\0\0\0\0\0\0").unwrap();
        out.close().unwrap();
    }
    select::<1>();
    let first = SamReaderFactory::make();
    select::<2>();
    let held = SamReaderFactory::makeDefault();
    let current = SamReaderFactory::make();
    SamReaderFactory::setDefaultValidationStringency(ValidationStringency::SILENT);
    select::<3>();
    let refreshed = SamReaderFactory::makeDefault();
    assert_eq!(
        refreshed.validationStringency(),
        ValidationStringency::SILENT
    );
    assert_eq!(held.validationStringency(), ValidationStringency::STRICT);
    for (factory, expected) in [
        (first, 1),
        (held, 1),
        (current, 2),
        (refreshed, 2),
        (SamReaderFactory::make(), 3),
    ] {
        FACTORY_USED.store(0, Relaxed);
        let resource = SamInputResource::ofInputStream(&bam[..]);
        let mut reader = factory.openResource(resource).unwrap();
        assert!(reader.iterator().unwrap().next().is_none());
        reader.close().unwrap();
        assert_eq!(FACTORY_USED.load(Relaxed), expected);
    }
}
