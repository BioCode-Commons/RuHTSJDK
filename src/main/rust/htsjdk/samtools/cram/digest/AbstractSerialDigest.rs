//! Shared accumulation order for CRAM serial digests.
#![allow(non_snake_case)]
use super::Combine;
use std::io::{self, ErrorKind};

pub trait AbstractSerialDigest<T: Clone> {
    fn resetAndUpdate(&mut self, data: &[u8]);
    fn getValue(&mut self) -> T;
    fn asByteArray(&mut self) -> io::Result<Vec<u8>>;

    /// The accumulated value and the supplied operation are separate from
    /// the digest of the most recent call to resetAndUpdate.
    fn accumulator(&mut self) -> (&mut Option<T>, Option<&dyn Combine<T>>);

    fn add(&mut self, data: &[u8]) -> io::Result<()> {
        self.resetAndUpdate(data);
        let update = self.getValue();
        let (value, operation) = self.accumulator();
        match value.as_mut() {
            None => *value = Some(update),
            Some(current) => {
                let combine = operation.ok_or_else(|| {
                    io::Error::new(
                        ErrorKind::InvalidInput,
                        concat!(
                            "Cannot invoke \"htsjdk.samtools.cram.digest.Combine.combine(Object, Object)\"",
                            " because \"this.combine\" is null"
                        ),
                    )
                })?;
                combine.update(current, update)?;
            }
        }
        Ok(())
    }
}
