//! Sequential CRAM container iteration with one-container lookahead.
//! The explicit nextContainer method mirrors Java next, which only takes a
//! prefetched value. The Rust Iterator adapter calls hasNext before taking it.
#![allow(non_snake_case)]
use super::super::{
    io::{CountingInputStream, CramInput},
    structure::{Container, CramHeader},
};
use super::CramIO;
use crate::htsjdk::samtools::{util::RuntimeEOFException, SAMFileHeader};
use std::{
    io::{self, ErrorKind},
    sync::Arc,
};

type ReadContainer<S> =
    fn(&mut CountingInputStream<S>, Option<&CramHeader>) -> io::Result<Container>;

pub struct CramContainerIterator<S> {
    input: CountingInputStream<S>,
    header: Option<CramHeader>,
    sam: Arc<SAMFileHeader>,
    read: ReadContainer<S>,
    pending: Option<Container>,
    eof: bool,
    failed: bool,
}

/// ITF8 signals stream exhaustion with a message-free RuntimeEOFException.
pub(super) fn iterator_error(error: io::Error) -> io::Error {
    if error.kind() == ErrorKind::UnexpectedEof && error.get_ref().is_none() {
        io::Error::new(ErrorKind::UnexpectedEof, RuntimeEOFException::new())
    } else {
        error
    }
}

pub(super) fn read_headers(
    input: &mut (impl CramInput + ?Sized),
) -> io::Result<(CramHeader, Arc<SAMFileHeader>)> {
    let header = CramIO::readCramHeader(input)?;
    let sam = Container::readSAMFileHeaderContainer(&header.getCRAMVersion(), input, None)
        .map_err(iterator_error)?;
    Ok((header, Arc::new(sam)))
}

impl<S: CramInput> CramContainerIterator<S> {
    pub fn new(input: S) -> io::Result<Self> {
        Self::with_reader(input, Self::containerFromStream)
    }

    pub(super) fn with_reader(input: S, read: ReadContainer<S>) -> io::Result<Self> {
        let mut input = CountingInputStream::new(input);
        let (header, sam) = read_headers(&mut input)?;
        Ok(Self {
            input,
            header: Some(header),
            sam,
            read,
            pending: None,
            eof: false,
            failed: false,
        })
    }

    fn containerFromStream(
        input: &mut CountingInputStream<S>,
        header: Option<&CramHeader>,
    ) -> io::Result<Container> {
        let offset = input.getCount();
        let header = header.ok_or_else(|| io::Error::new(
            ErrorKind::BrokenPipe,
            "Cannot invoke \"htsjdk.samtools.cram.structure.CramHeader.getCRAMVersion()\" because \"this.cramHeader\" is null",
        ))?;
        Container::fromInputStream(&header.getCRAMVersion(), input, offset)
    }

    /// Consume the EOF container once, without exposing it as a data container.
    pub fn hasNext(&mut self) -> io::Result<bool> {
        if self.eof {
            return Ok(false);
        }
        if self.pending.is_none() {
            let next =
                (self.read)(&mut self.input, self.header.as_ref()).map_err(iterator_error)?;
            if next.isEOF() {
                self.eof = true;
                return Ok(false);
            }
            self.pending = Some(next);
        }
        Ok(true)
    }

    pub fn nextContainer(&mut self) -> Option<Container> {
        self.pending.take()
    }

    pub fn remove(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            ErrorKind::Unsupported,
            "Read only iterator.",
        ))
    }

    pub fn getCramHeader(&self) -> Option<&CramHeader> {
        self.header.as_ref()
    }
    pub fn getCramHeaderMut(&mut self) -> Option<&mut CramHeader> {
        self.header.as_mut()
    }
    pub fn getSamFileHeader(&self) -> &SAMFileHeader {
        &self.sam
    }
    pub fn sharedSamFileHeader(&self) -> Arc<SAMFileHeader> {
        self.sam.clone()
    }
    pub fn getCount(&self) -> i64 {
        self.input.getCount()
    }

    /// The SAM header remains available after closing the iterator.
    // CRAMIterator owns its header and only closes the counting stream.
    // Its caller may later resume reading from a buffered seekable source.
    pub(in crate::htsjdk::samtools) fn close_input(&mut self) -> io::Result<()> {
        self.input.close()
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.pending = None;
        self.header = None;
        self.input.close()
    }
}

impl<S: CramInput> Iterator for CramContainerIterator<S> {
    type Item = io::Result<Container>;

    /// Report a read failure once. The explicit methods still allow a retry.
    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        match self.hasNext() {
            Ok(true) => self.nextContainer().map(Ok),
            Ok(false) => None,
            Err(e) => {
                self.failed = true;
                Some(Err(e))
            }
        }
    }
}
