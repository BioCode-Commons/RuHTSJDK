//! Header-only CRAM iteration. The header declares how many bytes to skip,
//! including on the EOF container. No slice blocks are interpreted.
#![allow(non_snake_case)]
use super::super::{
    io::{CountingInputStream, CramInput, InputStreamUtils},
    structure::{Container, ContainerHeader, CramHeader},
};
use super::CramContainerIterator;
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::SAMFileHeader;
use std::{
    io::{self, ErrorKind},
    sync::Arc,
};

pub struct CramContainerHeaderIterator<S>(CramContainerIterator<S>);

impl<S: CramInput> CramContainerHeaderIterator<S> {
    pub fn new(input: S) -> io::Result<Self> {
        CramContainerIterator::with_reader(input, Self::containerFromStream).map(Self)
    }

    fn containerFromStream(
        input: &mut CountingInputStream<S>,
        header: Option<&CramHeader>,
    ) -> io::Result<Container> {
        let offset = input.getCount();
        let header = header.ok_or_else(|| thrown::null_pointer(ErrorKind::BrokenPipe, "Cannot invoke \"htsjdk.samtools.cram.structure.CramHeader.getCRAMVersion()\" because the return value of \"htsjdk.samtools.cram.build.CramContainerHeaderIterator.getCramHeader()\" is null"))?;
        let h = ContainerHeader::fromInputStream(&header.getCRAMVersion(), input)?;
        InputStreamUtils::skipFully(input, i64::from(h.getContainerBlocksByteSize()))?;
        Ok(Container::fromContainerHeader(h, offset))
    }

    pub fn hasNext(&mut self) -> io::Result<bool> {
        self.0.hasNext()
    }
    pub fn nextContainer(&mut self) -> Option<Container> {
        self.0.nextContainer()
    }
    pub fn remove(&mut self) -> io::Result<()> {
        self.0.remove()
    }
    pub fn getCramHeader(&self) -> Option<&CramHeader> {
        self.0.getCramHeader()
    }
    pub fn getCramHeaderMut(&mut self) -> Option<&mut CramHeader> {
        self.0.getCramHeaderMut()
    }
    pub fn getSamFileHeader(&self) -> &SAMFileHeader {
        self.0.getSamFileHeader()
    }
    pub fn sharedSamFileHeader(&self) -> Arc<SAMFileHeader> {
        self.0.sharedSamFileHeader()
    }
    pub fn getCount(&self) -> i64 {
        self.0.getCount()
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.0.close()
    }
}

impl<S: CramInput> Iterator for CramContainerHeaderIterator<S> {
    type Item = io::Result<Container>;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}
