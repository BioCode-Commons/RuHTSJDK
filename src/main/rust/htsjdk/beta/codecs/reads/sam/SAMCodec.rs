//! Signature and extension checks shared by SAM versions.
#![allow(non_snake_case)]

use crate::htsjdk::{
    beta::{
        io::bundle::{BundleResourceError as Error, SignatureStream},
        plugin::reads::ReadsFormats,
    },
    io::IOPath,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct SAMCodec;
impl SAMCodec {
    const HEADER: &'static [u8; 3] = b"@HD";
    pub fn getFileFormat(&self) -> &'static str {
        ReadsFormats::SAM
    }
    pub fn ownsURI(&self, _path: &dyn IOPath) -> bool {
        false
    }
    pub fn canDecodeURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        Ok(path.hasExtension(".sam")?)
    }
    pub fn canDecodeSignature(
        &self,
        stream: &mut SignatureStream,
        source: &str,
    ) -> Result<bool, Error> {
        let mut signature = [0; Self::HEADER.len()];
        stream
            .readInto(&mut signature, 0, Self::HEADER.len())
            .map_err(|e| {
                Error::io(
                    format!("Failure reading signature from stream for {source}"),
                    e,
                )
            })?;
        Ok(&signature == Self::HEADER)
    }
    pub fn getSignatureLength(&self) -> i32 {
        Self::HEADER.len() as i32
    }
    pub fn getSignatureProbeLength(&self) -> i32 {
        self.getSignatureLength()
    }
}
