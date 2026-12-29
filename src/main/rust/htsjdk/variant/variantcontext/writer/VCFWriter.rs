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

//! VCF 4.2 writer with sorted metadata, optional site-only output and indexing.
//! The stream receives ISO-8859-1 bytes, while the reusable header formatter
//! returns text so BCF can encode its header separately using UTF-8.
#![allow(non_snake_case)]
use super::{
    super::{Allele, VariantAttribute, VariantContext, VariantContextBuilder, VariantContextError},
    IndexingVariantContextWriter as Base, VariantContextWriter,
};
use crate::htsjdk::{
    samtools::{
        util::{Locatable, OrderedSpill, RuntimeIOException},
        SAMSequenceDictionary,
    },
    tribble::{
        index::{DynamicIndexCreator, IndexCreator},
        Feature,
    },
    variant::vcf::{
        decode_text, describe_record, BCFCopyReader, VCFCallBlock, VCFEncoder, VCFHeader,
        VCFHeaderLineType, VCFHeaderVersion, VCFPlainSite, VCFSiteInfo, VCFStreamRecord,
    },
};
use std::{
    fmt::{self, Write as _},
    io::{self, Write},
    path::Path,
    sync::{Arc, Weak},
};

pub struct VCFWriter<W, I = DynamicIndexCreator> {
    base: Base<W, I>,
    encoder: Option<VCFEncoder>,
    no_genotypes: bool,
    allow_missing: bool,
    full_format: bool,
    written: bool,
    closed: bool,
    pending: String,
    /// The INFO declarations that agreed with the header, the last ones and those before them.
    checked_info: Option<Arc<VCFSiteInfo>>,
    prior_info: Vec<Weak<VCFSiteInfo>>,
}
/// The place of a record that exists only as text, and the record for the messages
struct Place<'a, F> {
    contig: &'a str,
    start: i32,
    end: i32,
    record: F,
}
impl<'a, F> Place<'a, F> {
    fn of(block: &'a dyn Feature, record: F) -> Self {
        Self {
            contig: block.getContig().unwrap_or_default(),
            start: block.getStart(),
            end: block.getEnd(),
            record,
        }
    }
}
impl<F> Locatable for Place<'_, F> {
    fn getContig(&self) -> Option<&str> {
        Some(self.contig)
    }
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
}
impl<F: Fn() -> io::Result<VariantContext>> Feature for Place<'_, F> {
    fn description(&self) -> String {
        describe_record(self, (self.record)())
    }
}
fn state(message: &str) -> io::Error {
    io::Error::other(VariantContextError::state(message))
}
fn reject_unsupported(header: &VCFHeader) -> io::Result<()> {
    if let Some(version) = header
        .getVCFHeaderVersion()
        .filter(|v| *v >= VCFHeaderVersion::VCF4_3)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            VariantContextError::argument(format!(
                "Writing VCF version {version} is not implemented"
            )),
        ));
    }
    Ok(())
}
impl<W: Write> VCFWriter<W> {
    pub fn new(
        location: Option<&Path>,
        output: W,
        refDict: Option<SAMSequenceDictionary>,
        enableOnTheFlyIndexing: bool,
        doNotWriteGenotypes: bool,
        allowMissingFieldsInHeader: bool,
        writeFullFormatField: bool,
    ) -> io::Result<Self> {
        let name = Base::<W>::writerName(location, Some(""))?;
        let base = Base::new(name, location, output, refDict, enableOnTheFlyIndexing)?;
        Ok(Self::fromIndexingWriter(
            base,
            doNotWriteGenotypes,
            allowMissingFieldsInHeader,
            writeFullFormatField,
        ))
    }
}
impl<W: Write, I: IndexCreator> VCFWriter<W, I> {
    #[allow(clippy::too_many_arguments)]
    pub fn withIndexCreator(
        location: Option<&Path>,
        output: W,
        refDict: Option<SAMSequenceDictionary>,
        indexCreator: I,
        enableOnTheFlyIndexing: bool,
        doNotWriteGenotypes: bool,
        allowMissingFieldsInHeader: bool,
        writeFullFormatField: bool,
    ) -> io::Result<Self> {
        let name = Base::<W, I>::writerName(location, Some(""))?;
        let base = Base::withIndexCreator(
            name,
            location,
            output,
            refDict,
            enableOnTheFlyIndexing.then_some(indexCreator),
        );
        Ok(Self::fromIndexingWriter(
            base,
            doNotWriteGenotypes,
            allowMissingFieldsInHeader,
            writeFullFormatField,
        ))
    }
    pub fn fromIndexingWriter(
        base: Base<W, I>,
        doNotWriteGenotypes: bool,
        allowMissingFieldsInHeader: bool,
        writeFullFormatField: bool,
    ) -> Self {
        Self {
            base,
            encoder: None,
            no_genotypes: doNotWriteGenotypes,
            allow_missing: allowMissingFieldsInHeader,
            full_format: writeFullFormatField,
            written: false,
            closed: false,
            pending: String::with_capacity(16 * 1024),
            checked_info: None,
            prior_info: Vec::new(),
        }
    }
    pub fn getHeader(&self) -> Option<&VCFHeader> {
        self.encoder.as_ref().and_then(VCFEncoder::getVCFHeader)
    }
    fn flush_line(&mut self) -> io::Result<()> {
        if self.closed {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"));
        }
        if self.pending.is_ascii() {
            self.base.write_all(self.pending.as_bytes())?;
        } else {
            let latin: Vec<_> = self
                .pending
                .chars()
                .map(|c| u8::try_from(c as u32).unwrap_or(b'?'))
                .collect();
            self.base.write_all(&latin)?;
        }
        self.pending.clear();
        self.written = true;
        Ok(())
    }
}
// Static Java helpers do not depend on the concrete output stream type.
impl VCFWriter<Vec<u8>> {
    pub const fn getVersionLine() -> &'static str {
        "##fileformat=VCFv4.2"
    }
    pub fn writeHeaderTo<'h>(
        header: &'h VCFHeader,
        writer: &mut (impl fmt::Write + ?Sized),
        versionLine: &str,
        streamNameForError: &str,
    ) -> io::Result<&'h VCFHeader> {
        reject_unsupported(header)?;
        let failure = |_: fmt::Error| {
            io::Error::other(RuntimeIOException::withMessage(format!(
                "IOException writing the VCF header to {streamNameForError}"
            )))
        };
        writeln!(writer, "{versionLine}").map_err(failure)?;
        for line in header
            .getMetaDataInSortedOrder()
            .map_err(io::Error::other)?
        {
            if !VCFHeaderVersion::isFormatString(line.getKey()) {
                writeln!(writer, "##{}", line.toString().map_err(io::Error::other)?)
                    .map_err(failure)?;
            }
        }
        writer.write_char('#').map_err(failure)?;
        for (i, field) in header.getHeaderFields().iter().enumerate() {
            if i > 0 {
                writer.write_char('\t').map_err(failure)?;
            }
            writer.write_str(field.name()).map_err(failure)?;
        }
        if header.hasGenotypingData() {
            writer.write_str("\tFORMAT").map_err(failure)?;
            for sample in header.getGenotypeSamples() {
                write!(writer, "\t{sample}").map_err(failure)?;
            }
        }
        writer.write_char('\n').map_err(failure)?;
        Ok(header)
    }
}
impl<W: Write, I: IndexCreator> VCFWriter<W, I> {
    pub fn getOutputStream(&mut self) -> &mut Base<W, I> {
        self.base.getOutputStream()
    }
    pub fn getStreamName(&self) -> &str {
        self.base.getStreamName()
    }
    pub fn getRefDict(&self) -> Option<&SAMSequenceDictionary> {
        self.base.getRefDict()
    }
    pub fn getPosition(&self) -> i64 {
        self.base.getPosition()
    }
}
impl<W: Write, I: IndexCreator> VariantContextWriter for VCFWriter<W, I> {
    fn writeHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.setHeader(header)?;
        let active = self
            .encoder
            .as_ref()
            .and_then(VCFEncoder::getVCFHeader)
            .expect("header installed");
        VCFWriter::writeHeaderTo(
            active,
            &mut self.pending,
            VCFWriter::getVersionLine(),
            self.base.getStreamName(),
        )?;
        // The header can be longer than the blocks that are written at once.
        self.flush_line()
            .and_then(|()| self.base.settle())
            .map_err(|e| {
                io::Error::other(RuntimeIOException::withMessageAndCause(
                    format!("Couldn't write file {}", self.base.getStreamName()),
                    e,
                ))
            })
    }
    fn setHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        reject_unsupported(header)?;
        if self.written {
            return Err(state("The header cannot be modified after the header or variants have been written to the output stream."));
        }
        let active = if self.no_genotypes {
            VCFHeader::fromMetaData(
                header
                    .getMetaDataInSortedOrder()
                    .map_err(io::Error::other)?,
            )
        } else {
            header.clone()
        };
        self.encoder = Some(VCFEncoder::new(
            active,
            self.allow_missing,
            self.full_format,
        ));
        self.checked_info = None;
        self.prior_info.clear();
        Ok(())
    }
    // Equivalence: EQH-VCF-COPY
    fn copyBCF(&mut self, input: BCFCopyReader) -> io::Result<()> {
        if self.written && !self.closed && !self.no_genotypes && self.pending.is_empty() {
            if let Some(header) = self.getHeader() {
                input.project_to_text(header);
            }
        }
        input.copy(self, None, |writer, record| {
            writer.index(&record)?;
            writer.pending = record.rendered.expect("text plan installed");
            writer.finish_variant()
        })
    }
    // Equivalence: EQH-VCF-COPY
    fn tryWriteUnfilteredSnp(
        &mut self,
        contig: &str,
        position: i32,
        reference: u8,
        alternate: u8,
        info: &[(&str, VariantAttribute)],
    ) -> io::Result<bool> {
        // Only scalar INFO in TreeMap order. Reject unsupported input
        // before touching the index, stream or an earlier pending line.
        let Some(header) = self.getHeader() else {
            return Ok(false);
        };
        if !self.pending.is_empty()
            || self.full_format
            || position <= 0
            || contig.is_empty()
            || !contig.bytes().all(|b| b.is_ascii_graphic())
            || !b"ACGT".contains(&reference)
            || !b"ACGT".contains(&alternate)
            || reference == alternate
            || info.is_empty()
        {
            return Ok(false);
        }
        let samples = header.getGenotypeSamples().len();
        if samples != 0 && !header.hasFormatLine("GT") {
            return Ok(false);
        }
        let mut previous = "";
        for &(key, ref value) in info {
            if key <= previous
                || key == "END"
                || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Ok(false);
            }
            previous = key;
            let kind = match value {
                VariantAttribute::Integer(_) => VCFHeaderLineType::Integer,
                VariantAttribute::String(text)
                    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric()) =>
                {
                    VCFHeaderLineType::String
                }
                _ => return Ok(false),
            };
            if !header.getInfoHeaderLine(key).is_some_and(|line| {
                line.getType() == kind && line.isFixedCount() && line.getCount().ok() == Some(1)
            }) {
                return Ok(false);
            }
        }
        let record = || {
            let mut builder = VariantContextBuilder::new();
            let place = i64::from(position);
            builder.chr(contig).start(place).stop(place);
            for (key, value) in info {
                builder.attribute(*key, value.clone());
            }
            let allele = |base, reference| Allele::createByte(base, reference);
            let alleles = [allele(reference, true), allele(alternate, false)];
            builder.alleles(alleles.into_iter().flatten().collect::<Vec<_>>());
            builder.make().map_err(io::Error::other)
        };
        self.index(&Place {
            contig,
            start: position,
            end: position,
            record,
        })?;
        let line = &mut self.pending;
        write!(
            line,
            "{contig}\t{position}\t.\t{}\t{}\t.\t.\t",
            char::from(reference),
            char::from(alternate)
        )
        .unwrap();
        for (i, (key, value)) in info.iter().enumerate() {
            if i > 0 {
                line.push(';');
            }
            line.push_str(key);
            line.push('=');
            match value {
                VariantAttribute::Integer(n) => write!(line, "{n}").unwrap(),
                VariantAttribute::String(text) => line.push_str(text),
                _ => unreachable!(),
            }
        }
        // An absent sample is rendered by the default VCFEncoder as the
        // missing diploid genotype. Site-only headers have no samples.
        if samples != 0 {
            line.push_str("\tGT");
            for _ in 0..samples {
                line.push_str("\t./.");
            }
        }
        self.finish_variant()?;
        Ok(true)
    }
    // Equivalence: EQH-VCF-COPY
    fn tryWriteFilteredCalls(
        &mut self,
        block: &VCFCallBlock,
        site: &str,
        gt: &str,
    ) -> io::Result<bool> {
        let Some(header) = self.getHeader() else {
            return Ok(false);
        };
        let label = |text: &str| {
            !text.is_empty()
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        };
        if self.no_genotypes
            || self.full_format
            || !block.matches_header(header)
            || !header.hasFormatLine("GT")
            || !header.hasFormatLine("FT")
            || if let Some(filter) = block.projectedSiteFilter() {
                !gt.is_empty()
                    || site != filter
                    || !(site == "PASS"
                        || site
                            .split(';')
                            .all(|name| label(name) && header.hasFilterLine(name)))
            } else {
                !(site == "PASS" || label(site) && header.hasFilterLine(site))
            }
            // GenotypeBuilder.filter takes PASS for no filter.
            || gt == "PASS"
            || (!gt.is_empty() && !gt.split(';').all(label))
        {
            return Ok(false);
        }
        let active = self.shared_header();
        self.index(&Place::of(block, || {
            let mut line = String::new();
            block.append_filtered(&mut line, site, gt);
            let record = decode_text(&line, &active)?;
            record.getGenotypes().decode().map_err(io::Error::other)?;
            Ok(record)
        }))?;
        block.append_filtered(&mut self.pending, site, gt);
        self.finish_variant()?;
        Ok(true)
    }
    // Equivalence: EQH-VCF-COPY
    fn tryWritePlainSite(&mut self, site: &VCFPlainSite) -> io::Result<bool> {
        if self.no_genotypes
            || self.full_format
            || self.getHeader().is_none_or(|h| !site.compatible_samples(h))
        {
            return Ok(false);
        }
        if let Some(keys) = site.info_keys().filter(|keys| {
            self.checked_info
                .as_ref()
                .is_none_or(|plan| !Arc::ptr_eq(plan, keys) && !plan.same_declarations(keys))
                && !(keys.canonical()
                    && self
                        .prior_info
                        .iter()
                        .any(|known| std::ptr::eq(known.as_ptr(), Arc::as_ptr(keys))))
        }) {
            let header = self.getHeader().expect("checked header");
            if !keys.compatible(header) {
                return Ok(false);
            }
            // Merging alternates between readers. Each reader shares one
            // immutable declaration plan, so a previously accepted plan
            // needs no second scan of all its filter and INFO lines.
            // Retain only weak identities, never a retired input header.
            if let Some(previous) = self.checked_info.replace(Arc::clone(keys)) {
                if previous.canonical() && Arc::strong_count(&previous) > 1 {
                    const LIMIT: usize = 16;
                    if self.prior_info.len() == LIMIT {
                        self.prior_info.retain(|known| known.strong_count() != 0);
                    }
                    if self.prior_info.len() < LIMIT {
                        self.prior_info.push(Arc::downgrade(&previous));
                    }
                }
            }
        }
        self.index(site)?;
        self.pending.push_str(site.text());
        self.finish_variant()?;
        Ok(true)
    }
    // Equivalence: EQH-VCF-COPY
    fn tryWriteOrderedRun(
        &mut self,
        header: &VCFHeader,
        input: &mut OrderedSpill<'_>,
        count: usize,
    ) -> io::Result<bool> {
        if self.no_genotypes
            || self.full_format
            || self.closed
            || !self.written
            || self.base.has_index()
            || !self.pending.is_empty()
            || self.getHeader().is_none_or(|active| {
                active.getGenotypeSamples() != header.getGenotypeSamples()
                    || (active.hasGenotypingData() && !active.hasFormatLine("GT"))
            })
        {
            return Ok(false);
        }
        // Preserve the writer's original error boundary and reuse its
        // pending line allocation. The collection verifies each run's end.
        for _ in 0..count {
            input.read_line(&mut self.pending)?;
            if self.pending.pop() != Some('\n') || !self.pending.is_ascii() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid private VCF run",
                ));
            }
            self.finish_variant()?;
        }
        Ok(true)
    }
    // Equivalence: EQH-VCF-COPY
    fn tryWriteReferenceBlock(
        &mut self,
        block: &VCFStreamRecord,
        source: &VCFHeader,
    ) -> io::Result<bool> {
        let VCFStreamRecord::ReferenceBlock { line, .. } = block else {
            return Ok(false);
        };
        let Some(header) = self.getHeader() else {
            return Ok(false);
        };
        if self.no_genotypes
            || self.full_format
            || !line.matches_header(header)
            || header.getGenotypeSamples() != source.getGenotypeSamples()
        {
            return Ok(false);
        }
        // VCFStreamCodec already checked the position, END, site columns
        // and the exact number of trailing fields. Keep the regular indexer.
        self.index(block)?;
        self.pending.push_str(line);
        self.finish_variant()?;
        Ok(true)
    }
    // Equivalence: EQH-VCF-COPY
    fn tryWriteReferenceBlockWithInfo(
        &mut self,
        block: &VCFStreamRecord,
        key: &str,
        value: &str,
    ) -> io::Result<bool> {
        let VCFStreamRecord::ReferenceBlock { line, .. } = block else {
            return Ok(false);
        };
        let Some(header) = self.getHeader() else {
            return Ok(false);
        };
        if self.no_genotypes
            || self.full_format
            || !line.matches_header(header)
            || key <= "END"
            || !key.bytes().all(|c| c.is_ascii_uppercase())
            || value.is_empty()
            || !value.bytes().all(|c| c.is_ascii_alphanumeric())
            || !header.getInfoHeaderLine(key).is_some_and(|field| {
                field.getType() == VCFHeaderLineType::String
                    && field.isFixedCount()
                    && field.getCount().ok() == Some(1)
            })
        {
            return Ok(false);
        }
        // The stream codec already certified a single END and exactly two
        // trailing columns. A later-sorting scalar string changes only INFO.
        let Some((prefix, _)) = line
            .rsplit_once('\t')
            .and_then(|(before_sample, _)| before_sample.rsplit_once('\t'))
        else {
            return Ok(false);
        };
        let active = self.shared_header();
        self.index(&Place::of(block, || {
            let text = format!("{prefix};{key}={value}{}", &line[prefix.len()..]);
            decode_text(&text, &active)
        }))?;
        self.pending.push_str(prefix);
        self.pending.push(';');
        self.pending.push_str(key);
        self.pending.push('=');
        self.pending.push_str(value);
        self.pending.push_str(&line[prefix.len()..]);
        self.finish_variant()?;
        Ok(true)
    }
    fn add(&mut self, vc: VariantContext) -> io::Result<()> {
        let result = self.write_record(&vc);
        self.settled(result)
    }
    fn checkError(&self) -> bool {
        self.base.checkError()
    }
    fn close(&mut self) -> io::Result<()> {
        self.closed = true;
        self.pending.clear();
        self.settle()?;
        self.base.close()
    }
    fn settle(&mut self) -> io::Result<()> {
        let result = self.base.settle();
        result.map_err(|e| self.write_error(e))
    }
}
impl<W: Write, I: IndexCreator> VCFWriter<W, I> {
    fn write_error(&self, error: io::Error) -> io::Error {
        io::Error::other(RuntimeIOException::withMessageAndCause(
            format!(
                "Unable to write the VCF object to {}",
                self.base.getStreamName()
            ),
            error,
        ))
    }
    /// The first failure of the output counts, see `settle`.
    fn settled(&mut self, result: io::Result<()>) -> io::Result<()> {
        if result.is_err() {
            self.settle()?;
        }
        result
    }
    fn shared_header(&self) -> Arc<VCFHeader> {
        let header = self.encoder.as_ref().and_then(VCFEncoder::shared_header);
        Arc::clone(header.expect("checked header"))
    }
    fn index(&mut self, feature: &dyn Feature) -> io::Result<()> {
        let result = self.base.addFeature(feature);
        self.settled(result)
    }
    fn finish_variant(&mut self) -> io::Result<()> {
        self.pending.push('\n');
        let result = self.flush_line().map_err(|e| self.write_error(e));
        self.settled(result)
    }
    fn write_record(&mut self, vc: &VariantContext) -> io::Result<()> {
        self.base.add(vc)?;
        let encoder=self.encoder.as_ref().ok_or_else(||state("Unable to write the VCF: header is missing, try to call writeHeader or setHeader first."))?;
        let site;
        let context = if self.no_genotypes {
            site = VariantContextBuilder::fromVariant(vc)
                .noGenotypes()
                .make()
                .map_err(io::Error::other)?;
            &site
        } else {
            vc
        };
        // A failed field validation leaves the prefix in the writer's
        // private buffer. A later successful record flushes that prefix too.
        encoder
            .write(&mut self.pending, context)
            .map_err(io::Error::other)?;
        self.pending.push('\n');
        self.flush_line().map_err(|e| self.write_error(e))
    }
}
