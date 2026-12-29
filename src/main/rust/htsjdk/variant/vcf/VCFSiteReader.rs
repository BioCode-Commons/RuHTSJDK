/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */
//! Reading variants for callers that do not need all of a record. There is no counterpart in
//! HTSJDK. `VCFSiteReader::new` gives the places and types of the variants in a VCF file, and
//! `VCFFileReader::openSites` and its relatives give records that can still be text. A pass over
//! a `VCFSiteReader` gives an item for each record that a pass over a `VCFFileReader` gives, and
//! the same error where that fails.
#![allow(non_snake_case)]

use super::{
    vcf_file_reader::{translate_close_error, translate_iterator_error},
    VCFCodec, VCFHeader, VCFSiteRecord,
};
use crate::htsjdk::{
    samtools::util::{file_uri, Locatable},
    tribble::{
        index::tabix::TabixFormat,
        readers::{AsciiLineReaderIterator, LineIterator, LineIteratorImpl, SynchronousLineReader},
        AbstractFeatureReader, AsciiFeatureCodec, CloseableTribbleIterator, Feature, FeatureCodec,
        FeatureReader, TribbleException,
    },
    variant::variantcontext::{VariantContext, VariantType},
};
use std::{
    io::{self, Read},
    path::Path,
    sync::Arc,
};

// Equivalence: EQH-SITE-READER
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantSite {
    pub(super) contig: Arc<str>,
    pub(super) start: i32,
    pub(super) end: i32,
    pub(super) kind: VariantType,
}
impl VariantSite {
    pub fn getType(&self) -> VariantType {
        self.kind
    }
}
impl From<&VariantContext> for VariantSite {
    fn from(record: &VariantContext) -> Self {
        Self {
            contig: record.shared_contig(),
            start: record.getStart(),
            end: record.getEnd(),
            kind: record.getType(),
        }
    }
}
impl Locatable for VariantSite {
    fn getContig(&self) -> Option<&str> {
        Some(&self.contig)
    }
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
}
impl Feature for VariantSite {}

// Equivalence: EQH-SITE-READER
struct SiteCodec(VCFCodec);
impl FeatureCodec for SiteCodec {
    type Record = VariantSite;
    type Header = Arc<VCFHeader>;
    type Source<R: Read> = LineIteratorImpl<SynchronousLineReader<R>>;
    type IndexableSource<R: Read> = AsciiLineReaderIterator<R>;
    fn getFeatureType(&self) -> &'static str {
        self.0.getFeatureType()
    }
    fn canDecode(&self, path: &str) -> bool {
        FeatureCodec::canDecode(&self.0, path)
    }
    fn getTabixFormat(&self) -> Result<TabixFormat, TribbleException> {
        FeatureCodec::getTabixFormat(&self.0)
    }
}
impl AsciiFeatureCodec for SiteCodec {
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<VariantSite>> {
        match self.0.plain_site(line) {
            Some(site) => Ok(Some(site)),
            None => Ok(self.0.decodeLine(line)?.as_ref().map(VariantSite::from)),
        }
    }
    fn readActualHeader(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Header>> {
        AsciiFeatureCodec::readActualHeader(&mut self.0, source)
    }
}

// Equivalence: EQH-SITE-READER
pub struct VCFSiteReader<R: Feature + 'static = VCFSiteRecord> {
    pub(super) reader: Box<dyn FeatureReader<Record = R, Header = Arc<VCFHeader>>>,
}
impl VCFSiteReader<VariantSite> {
    /// Open a VCF file, which may be compressed. An index is not required.
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let uri = file_uri(path.as_ref())?;
        let codec = SiteCodec(VCFCodec::new());
        let reader = AbstractFeatureReader::getFeatureReaderWithOptions(&uri, None, codec, false)?;
        Ok(Self { reader })
    }
}
impl<R: Feature + 'static> VCFSiteReader<R> {
    pub fn getHeader(&self) -> Option<&Arc<VCFHeader>> {
        self.reader.getHeader()
    }
    pub fn iterator(&mut self) -> io::Result<Box<dyn CloseableTribbleIterator<R> + '_>> {
        self.reader.iterator().map_err(translate_iterator_error)
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.reader.close().map_err(translate_close_error)
    }
}
