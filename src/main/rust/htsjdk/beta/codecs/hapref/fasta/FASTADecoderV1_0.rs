//! FASTA decoder for local bundle paths and uncompressed seekable streams.
#![allow(non_snake_case, non_camel_case_types)]

use super::FASTACodecV1_0;
use crate::htsjdk::{
    beta::{
        io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType as Kind},
        plugin::{
            hapref::HaploidReferenceFormats,
            interval::{HtsQuery, HtsQueryResult},
            HtsDecoder, HtsVersion,
        },
    },
    samtools::{
        reference::{
            ReferenceSequence, ReferenceSequenceFile, ReferenceSequenceFileFactory as Factory,
        },
        util::CloseableIterator,
        SAMException, SAMSequenceDictionary,
    },
};
use std::io;

pub struct FASTADecoderV1_0 {
    display_name: String,
    bundle: Bundle,
    reference: Box<dyn ReferenceSequenceFile>,
    close_error: Option<io::Error>,
}

fn sam(error: SAMException) -> Error {
    Error::new(error.getClassName(), error.to_string())
}

fn close_error(error: io::Error) -> Error {
    Error::io(format!("java.io.IOException: {error}"), error)
}

impl FASTADecoderV1_0 {
    pub fn new(bundle: &Bundle) -> Result<Self, Error> {
        let display_name = bundle.getPrimaryResource().getDisplayName().to_owned();
        let resource = bundle.getOrThrow(Kind::CT_HAPLOID_REFERENCE)?;
        let reference = if resource.getIOPath().is_some() {
            Factory::getReferenceSequenceFileFromBundle(bundle, true, true)?
        } else {
            let stream = resource.getSeekableStream()?.ok_or_else(|| {
                Error::new(
                    "java.lang.IllegalArgumentException",
                    format!(
                    "The reference resource {} is not able to supply the required seekable stream",
                    resource.getDisplayName()),
                )
            })?;
            Factory::fromStream(resource.getDisplayName(), stream, None).map_err(sam)?
        };
        // getHeader has no way to report a damaged dictionary. Unlike in HTSJDK,
        // a caller that reads only sequences therefore fails here as well.
        reference.getSequenceDictionary().map_err(sam)?;
        Ok(Self {
            display_name,
            bundle: bundle.clone(),
            reference,
            close_error: None,
        })
    }

    /// Transfer the open reference file to a consumer retaining it beyond
    /// the decoder's lifetime. The consumer becomes responsible for closing it.
    pub fn intoReferenceSequenceFile(self) -> Box<dyn ReferenceSequenceFile> {
        self.reference
    }

    pub fn getReferenceSequenceFile(&mut self) -> &mut dyn ReferenceSequenceFile {
        self.reference.as_mut()
    }
}

impl HtsDecoder<SAMSequenceDictionary, ReferenceSequence> for FASTADecoderV1_0 {
    fn getFileFormat(&self) -> &str {
        HaploidReferenceFormats::FASTA
    }
    fn getVersion(&self) -> HtsVersion {
        FASTACodecV1_0::VERSION_1
    }
    fn getDisplayName(&self) -> &str {
        &self.display_name
    }
    fn getHeader(&self) -> Option<&SAMSequenceDictionary> {
        self.reference.getSequenceDictionary().ok().flatten()
    }

    /// The native iterator has an infallible close hook. Report any error
    /// deferred by that hook at the decoder's next explicit close.
    fn close(&mut self) -> Result<(), Error> {
        let result = self.reference.close();
        if let Some(error) = self.close_error.take() {
            return Err(close_error(error));
        }
        result.map_err(close_error)
    }
}

impl HtsQuery<ReferenceSequence> for FASTADecoderV1_0 {
    type Error = Error;
    fn iterator(&mut self) -> HtsQueryResult<'_, ReferenceSequence, Error> {
        self.reference.reset().map_err(sam)?;
        let next = self.reference.nextSequence().map_err(sam)?;
        Ok(Box::new(Sequences {
            reference: self.reference.as_mut(),
            next,
            close_error: &mut self.close_error,
        }))
    }
    fn isQueryable(&self) -> bool {
        self.hasIndex()
    }
    fn hasIndex(&self) -> bool {
        // HTSJDK 5.0.0 checks READS_INDEX here, even though its reference
        // file factory opens the index using REFERENCE_INDEX.
        self.bundle.get(Kind::CT_READS_INDEX).is_some() && self.reference.isIndexed()
    }
}

struct Sequences<'a> {
    reference: &'a mut dyn ReferenceSequenceFile,
    next: Option<ReferenceSequence>,
    close_error: &'a mut Option<io::Error>,
}
impl Iterator for Sequences<'_> {
    type Item = Result<ReferenceSequence, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        let current = self.next.take()?;
        match self.reference.nextSequence() {
            Ok(next) => {
                self.next = next;
                Some(Ok(current))
            }
            Err(error) => {
                self.next = Some(current);
                Some(Err(sam(error)))
            }
        }
    }
}

impl CloseableIterator for Sequences<'_> {
    fn hasNext(&mut self) -> bool {
        self.next.is_some()
    }
    fn close(&mut self) {
        if let Err(error) = self.reference.close() {
            self.close_error.get_or_insert(error);
        }
    }
}
