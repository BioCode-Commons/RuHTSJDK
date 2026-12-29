//! Seekable CRAM container iteration over pairs of virtual file pointers.
//! A boundary compares the current *byte* position to its inclusive end.
//! It can return the EOF container if the supplied span covers its start.
#![allow(non_snake_case)]

use super::super::{
    io::{CountingInputStream, InputStreamUtils},
    structure::{Container, CramHeader},
};
use super::cram_container_iterator::{iterator_error, read_headers};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{seekablestream::SeekableStream, util::IteratorError, SAMFileHeader};
use std::{
    io::{self, ErrorKind},
    sync::Arc,
    vec,
};

struct Boundary {
    start: i64,
    end: i64,
}

pub struct CramSpanContainerIterator<S> {
    input: S,
    header: Option<CramHeader>,
    sam: Arc<SAMFileHeader>,
    current: Boundary,
    remaining: vec::IntoIter<Boundary>,
    failed: bool,
}

impl<S: SeekableStream> CramSpanContainerIterator<S> {
    /// Seek to zero and consume both file headers before checking any span.
    pub fn fromFileSpan(mut input: S, coordinates: &[i64]) -> io::Result<Self> {
        input.seek(0)?;
        let (header, sam) = read_headers(&mut CountingInputStream::new(
            InputStreamUtils::fromSeekable(&mut input),
        ))?;
        let mut boundaries = Vec::with_capacity(coordinates.len() / 2);
        for pair in coordinates.chunks(2) {
            let [start, end] = *pair else {
                let n = coordinates.len();
                return Err(thrown::array_index(
                    ErrorKind::InvalidInput,
                    format!("Index {n} out of bounds for length {n}"),
                ));
            };
            // Ordering is checked before the low 16 bits are discarded.
            if start >= end {
                return Err(thrown::runtime(
                    ErrorKind::InvalidInput,
                    "Boundary start is greater than end.",
                ));
            }
            boundaries.push(Boundary {
                start: start >> 16,
                end: end >> 16,
            });
        }
        let mut remaining = boundaries.into_iter();
        let current = remaining.next().ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidInput,
                IteratorError::NoSuchElementException,
            )
        })?;
        Ok(Self {
            input,
            header: Some(header),
            sam,
            current,
            remaining,
            failed: false,
        })
    }

    /// HTSJDK advances at most one boundary per call, even if the following
    /// boundary is already behind the current stream position.
    pub fn hasNext(&mut self) -> io::Result<bool> {
        if self.input.position()? <= self.current.end {
            return Ok(true);
        }
        let Some(boundary) = self.remaining.next() else {
            return Ok(false);
        };
        self.current = boundary;
        Ok(self.input.position()? <= self.current.end)
    }

    /// Java next operates on the current boundary directly, without calling
    /// the enclosing iterator's hasNext or rewinding an overlapping span.
    pub fn nextContainer(&mut self) -> io::Result<Container> {
        if self.input.position()? < self.current.start {
            self.input.seek(self.current.start)?;
        }
        if self.input.position()? > self.current.end {
            return Err(thrown::runtime(
                ErrorKind::UnexpectedEof,
                "No more containers in this boundary.",
            ));
        }
        let header = self.header.as_ref().ok_or_else(|| thrown::null_pointer(ErrorKind::BrokenPipe, "Cannot invoke \"htsjdk.samtools.cram.structure.CramHeader.getCRAMVersion()\" because the return value of \"htsjdk.samtools.cram.build.CramSpanContainerIterator.getCramHeader()\" is null"))?;
        let offset = self.input.position()?;
        Container::fromInputStream(
            &header.getCRAMVersion(),
            &mut InputStreamUtils::fromSeekable(&mut self.input),
            offset,
        )
        .map_err(iterator_error)
    }

    pub fn remove(&mut self) -> io::Result<()> {
        Err(thrown::runtime(ErrorKind::Unsupported, "Not allowed."))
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
    pub fn getRef(&self) -> &S {
        &self.input
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.header = None;
        self.input.close()
    }
}

impl<S: SeekableStream> Iterator for CramSpanContainerIterator<S> {
    type Item = io::Result<Container>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let result = match self.hasNext() {
            Ok(true) => self.nextContainer(),
            Ok(false) => return None,
            Err(e) => Err(e),
        };
        self.failed = result.is_err();
        Some(result)
    }
}
