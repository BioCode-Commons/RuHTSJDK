//! Contract shared by the CRAM BAI and CRAI index writers.
#![allow(non_snake_case)]

use super::{
    cram::{build::CramIO, common::CRAMVersion, io::InputStreamUtils, structure::Container},
    seekablestream::SeekableStream,
    util::RuntimeIOException,
    SAMException, SAMFileHeader, SortOrder, ValidationStringency,
};
use std::io::{self, ErrorKind};

pub trait CRAMIndexer {
    fn processContainer(
        &mut self,
        container: &Container,
        stringency: ValidationStringency,
    ) -> io::Result<()>;
    fn finish(&mut self) -> io::Result<()>;
}

pub(super) fn sam_error(error: SAMException) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}

pub(super) fn read_headers(
    stream: &mut (impl SeekableStream + ?Sized),
) -> io::Result<(CRAMVersion, SAMFileHeader)> {
    let mut input = InputStreamUtils::fromSeekable(stream);
    let version = CramIO::readCramHeader(&mut input)?.getCRAMVersion();
    let header = Container::readSAMFileHeaderContainer(&version, &mut input, None)?;
    let order = header.getSortOrder();
    if order != SortOrder::coordinate {
        return Err(sam_error(SAMException::withMessage(format!(
            "Input must be coordinate sorted (found {order}) to create an index."
        ))));
    }
    Ok((version, header))
}

pub(super) fn read_container(
    stream: &mut (impl SeekableStream + ?Sized),
    version: &CRAMVersion,
) -> io::Result<Container> {
    let offset = stream.position().map_err(|e| {
        io::Error::new(
            e.kind(),
            RuntimeIOException::withMessageAndCause("error getting stream position", e),
        )
    })?;
    Container::fromInputStream(version, &mut InputStreamUtils::fromSeekable(stream), offset)
}
