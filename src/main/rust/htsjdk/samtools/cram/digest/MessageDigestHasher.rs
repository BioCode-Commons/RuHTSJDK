//! Java MessageDigest-style accumulation over a resettable RustCrypto
//! digest. The caller supplies the digest algorithm and combining operation.
#![allow(non_snake_case)]
use super::{AbstractSerialDigest, ByteSumCombine, Combine};
use md5::{digest::FixedOutputReset, Digest, Md5};
use std::io;

pub struct MessageDigestHasher<D = Md5, C = ByteSumCombine> {
    digest: D,
    combine: Option<C>,
    pub value: Option<Vec<u8>>,
}
impl<C: Combine<Vec<u8>>> MessageDigestHasher<Md5, C> {
    pub fn withMd5(combine: C, value: Option<Vec<u8>>) -> Self {
        Self::new(Md5::new(), combine, value)
    }
}
impl<D: Digest + FixedOutputReset, C: Combine<Vec<u8>>> MessageDigestHasher<D, C> {
    pub fn new(digest: D, combine: C, value: Option<Vec<u8>>) -> Self {
        Self::withOptionalCombine(digest, Some(combine), value)
    }
    pub fn withOptionalCombine(digest: D, combine: Option<C>, value: Option<Vec<u8>>) -> Self {
        Self {
            digest,
            combine,
            value,
        }
    }
    pub fn resetAndUpdate(&mut self, data: &[u8]) {
        Digest::reset(&mut self.digest);
        Digest::update(&mut self.digest, data);
    }
    pub fn getValue(&mut self) -> Vec<u8> {
        Digest::finalize_reset(&mut self.digest).to_vec()
    }
    /// Java calls MessageDigest.digest() here too. After add(), that
    /// digest has already reset, while the combined bytes remain in value.
    pub fn asByteArray(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.getValue())
    }
    pub fn add(&mut self, data: &[u8]) -> io::Result<()> {
        <Self as AbstractSerialDigest<Vec<u8>>>::add(self, data)
    }
}
impl<D: Digest + FixedOutputReset, C: Combine<Vec<u8>>> AbstractSerialDigest<Vec<u8>>
    for MessageDigestHasher<D, C>
{
    fn resetAndUpdate(&mut self, data: &[u8]) {
        MessageDigestHasher::resetAndUpdate(self, data);
    }
    fn getValue(&mut self) -> Vec<u8> {
        MessageDigestHasher::getValue(self)
    }
    fn asByteArray(&mut self) -> io::Result<Vec<u8>> {
        MessageDigestHasher::asByteArray(self)
    }
    fn accumulator(&mut self) -> (&mut Option<Vec<u8>>, Option<&dyn Combine<Vec<u8>>>) {
        (
            &mut self.value,
            self.combine.as_ref().map(|c| c as &dyn Combine<Vec<u8>>),
        )
    }
}
