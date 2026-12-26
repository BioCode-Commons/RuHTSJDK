/*
 * Copyright (c) 2012 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! VCF 4 reader. The default accepts VCF 4.0 through 4.3.
#![allow(non_snake_case)]
pub struct VCFCodec(super::AbstractVCFCodec);
impl VCFCodec {
    pub const VCF4_MAGIC_HEADER: &'static str = "##fileformat=VCFv4";

    /// Preserve all ordinary VCF checks while indexing. Canonical one-sample
    /// reference blocks need only the interval already validated by the stream codec.
    pub fn intoIndexCodec(self) -> impl crate::htsjdk::tribble::index::FactoryCodec {
        VCFStreamCodec {
            codec: self,
            block_sample: None,
        }
    }

    /// For a fixed-header reader that has checked a non-emitting reference
    /// line and has no pending genotype errors requiring its text.
    #[doc(hidden)]
    pub fn advanceValidatedReference(&mut self) {
        self.0.advanceValidatedReference();
    }
}
super::abstract_vcf_codec::codec_traits!(VCFCodec, false, VCF4_MAGIC_HEADER);

use super::{VCFHeader, VCFHeaderLineType};
use crate::htsjdk::{
    samtools::util::Locatable,
    tribble::{
        index::tabix::TabixFormat, readers::LineIterator, AsciiFeatureCodec, Feature, FeatureCodec,
        TribbleException,
    },
    variant::variantcontext::VariantContext,
};
use std::{io, sync::Arc};

/// The text variant is restricted to records for which VCFEncoder with
/// the original header would write exactly the input line, excluding EOL.
pub enum VCFStreamRecord {
    Parsed(Box<VariantContext>),
    #[non_exhaustive]
    ReferenceBlock {
        line: VCFReferenceBlock,
    },
}

/// Keep the immutable text, validated offsets and input sample together.
/// Replacing just the text would invalidate both the interval and the index.
pub struct VCFReferenceBlock {
    text: String,
    contig_len: usize,
    start: i32,
    end: i32,
    sample: Arc<str>,
}
impl std::ops::Deref for VCFReferenceBlock {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}
impl VCFReferenceBlock {
    fn sample_name(header: &VCFHeader) -> Option<&str> {
        let [sample] = header.getGenotypeSamples() else {
            return None;
        };
        let field = header.getInfoHeaderLine("END")?;
        (header.samplesWereAlreadySorted()
            && field.getType() == VCFHeaderLineType::Integer
            && field.isFixedCount()
            && field.getCount().ok() == Some(1))
        .then_some(sample.as_str())
    }
    pub(crate) fn matches_header(&self, header: &VCFHeader) -> bool {
        Self::sample_name(header) == Some(&*self.sample)
    }
}

impl Locatable for VCFStreamRecord {
    fn getContig(&self) -> Option<&str> {
        Some(match self {
            Self::Parsed(vc) => vc.getContig(),
            Self::ReferenceBlock { line } => &line[..line.contig_len],
        })
    }
    fn getStart(&self) -> i32 {
        match self {
            Self::Parsed(vc) => vc.getStart(),
            Self::ReferenceBlock { line } => line.start,
        }
    }
    fn getEnd(&self) -> i32 {
        match self {
            Self::Parsed(vc) => vc.getEnd(),
            Self::ReferenceBlock { line } => line.end,
        }
    }
}
impl Feature for VCFStreamRecord {}

#[derive(Default)]
pub(super) struct VCFStreamCodec {
    codec: VCFCodec,
    block_sample: Option<Arc<str>>,
}

impl FeatureCodec for VCFStreamCodec {
    type Record = VCFStreamRecord;
    type Header = Arc<VCFHeader>;
    type Source<R: io::Read> = <VCFCodec as FeatureCodec>::Source<R>;
    type IndexableSource<R: io::Read> = <VCFCodec as FeatureCodec>::IndexableSource<R>;
    fn getFeatureType(&self) -> &'static str {
        self.codec.getFeatureType()
    }
    fn canDecode(&self, path: &str) -> bool {
        self.codec.canDecode(path)
    }
    fn getTabixFormat(&self) -> Result<TabixFormat, TribbleException> {
        FeatureCodec::getTabixFormat(&self.codec)
    }
}

impl VCFStreamCodec {
    pub(super) fn projected(keep_info: fn(&str) -> bool, keys: &'static [&'static str]) -> Self {
        let mut stream = Self::default();
        stream.codec.0.project(keep_info, keys);
        stream
    }
    fn block(&mut self, line: &str) -> Option<(usize, i32, i32, Arc<str>)> {
        fn coordinate(text: &str) -> Option<i32> {
            if !matches!(text.as_bytes().first(), Some(b'1'..=b'9')) {
                return None;
            }
            text.parse().ok()
        }
        // VCF4 retains the unparsed FORMAT and sample text in this case.
        // Only a canonical END, no ID or QUAL, and a one-base reference
        // have no formatting, trimming, ordering or MNP checks left to do.
        let source = self.block_sample.as_ref()?;
        if line.starts_with('#') || !line.is_ascii() {
            return None;
        }
        let (contig, rest) = line.split_once('\t')?;
        let (pos, rest) = rest.split_once('\t')?;
        let reference = rest.strip_prefix(".\t")?;
        if contig.is_empty()
            || !matches!(
                reference.as_bytes().first(),
                Some(b'A' | b'C' | b'G' | b'T' | b'N')
            )
        {
            return None;
        }
        let filter = reference[1..].strip_prefix("\t<NON_REF>\t.\t")?;
        let rest = filter
            .strip_prefix(".\tEND=")
            .or_else(|| filter.strip_prefix("PASS\tEND="))?;
        let (end, rest) = rest.split_once('\t')?;
        let (format, sample) = rest.split_once('\t')?;
        if format.is_empty() || sample.is_empty() || sample.contains('\t') {
            return None;
        }
        let start = coordinate(pos)?;
        let end = coordinate(end)?;
        if end < start || !self.codec.observeEncodedBlock(line) {
            return None;
        }
        Some((contig.len(), start, end, Arc::clone(source)))
    }

    fn parsed(&mut self, line: &str) -> io::Result<Option<VCFStreamRecord>> {
        self.codec
            .decodeLine(line)
            .map(|vc| vc.map(|v| VCFStreamRecord::Parsed(Box::new(v))))
    }
}

impl AsciiFeatureCodec for VCFStreamCodec {
    fn decodeIterator(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Record>> {
        self.decodeLineBuffer(&mut source.nextLine()?)
    }

    fn readActualHeader(
        &mut self,
        lines: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Header>> {
        let header = AsciiFeatureCodec::readActualHeader(&mut self.codec, lines)?;
        self.block_sample = header
            .as_deref()
            .and_then(VCFReferenceBlock::sample_name)
            .map(Arc::from);
        Ok(header)
    }
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<Self::Record>> {
        if let Some((contig_len, start, end, sample)) = self.block(line) {
            return Ok(Some(VCFStreamRecord::ReferenceBlock {
                line: VCFReferenceBlock {
                    text: line.to_owned(),
                    contig_len,
                    start,
                    end,
                    sample,
                },
            }));
        }
        self.parsed(line)
    }
    fn decodeLineBuffer(&mut self, line: &mut String) -> io::Result<Option<Self::Record>> {
        if let Some((contig_len, start, end, sample)) = self.block(line) {
            return Ok(Some(VCFStreamRecord::ReferenceBlock {
                line: VCFReferenceBlock {
                    text: std::mem::take(line),
                    contig_len,
                    start,
                    end,
                    sample,
                },
            }));
        }
        self.parsed(line)
    }
}
