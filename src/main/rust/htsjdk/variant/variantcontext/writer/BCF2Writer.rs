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

//! BCF 2.1 writer. Header and record sizes use little-endian integers.
//! A matching lazy BCF genotype block can be forwarded without decoding.
#![allow(non_snake_case)]
use super::{
    super::{GenotypeBuilder, VariantAttribute as Value, VariantContext, VariantContextBuilder},
    BCF2Encoder, BCF2FieldWriterManager, IndexingVariantContextWriter as Base, VCFWriter,
    VariantContextWriter,
};
use crate::htsjdk::{
    samtools::{util::RuntimeIOException, SAMSequenceDictionary},
    tribble::index::{DynamicIndexCreator, IndexCreator},
    variant::{
        bcf2::{
            BCF2Error as Error, BCF2LazyData, BCF2Type as Type, BCF2Utils as Utils, BCFVersion,
        },
        vcf::{BCFCopyReader, VCFConstants as C, VCFHeader},
    },
};
use std::{
    collections::HashMap,
    io::{self, Write},
    path::Path,
    sync::Arc,
};

pub struct BCF2Writer<W, I = DynamicIndexCreator> {
    base: Base<W, I>,
    header: Option<Arc<VCFHeader>>,
    contigs: HashMap<String, i32>,
    dictionary: HashMap<String, i32>,
    no_genotypes: bool,
    encoder: BCF2Encoder,
    fields: BCF2FieldWriterManager,
    last_input_header: Option<(Arc<VCFHeader>, bool)>,
    written: bool,
    closed: bool,
}
fn state(message: impl Into<String>) -> Error {
    Error::new("java.lang.IllegalStateException", message)
}
fn unknown_field(vc: &VariantContext, field: &str, kind: &str) -> Error {
    state(format!(
        "Found field {field} in the {kind} fields of VariantContext at {}:{} from {} but this hasn't been defined in the VCFHeader",
        vc.getContig(), vc.getStart(), vc.getSource().unwrap_or("null")
    ))
}

impl<W: Write> BCF2Writer<W> {
    pub fn new(
        location: Option<&Path>,
        output: W,
        refDict: Option<SAMSequenceDictionary>,
        enableOnTheFlyIndexing: bool,
        doNotWriteGenotypes: bool,
    ) -> io::Result<Self> {
        let name = Base::<W>::writerName(location, Some(""))?;
        let base = Base::new(name, location, output, refDict, enableOnTheFlyIndexing)?;
        Ok(Self::fromIndexingWriter(base, doNotWriteGenotypes))
    }
}
impl<W: Write, I: IndexCreator> BCF2Writer<W, I> {
    pub const MAJOR_VERSION: i32 = 2;
    pub const MINOR_VERSION: i32 = 1;

    pub fn withIndexCreator(
        location: Option<&Path>,
        output: W,
        refDict: Option<SAMSequenceDictionary>,
        indexCreator: I,
        enableOnTheFlyIndexing: bool,
        doNotWriteGenotypes: bool,
    ) -> io::Result<Self> {
        let name = Base::<W, I>::writerName(location, Some(""))?;
        let base = Base::withIndexCreator(
            name,
            location,
            output,
            refDict,
            enableOnTheFlyIndexing.then_some(indexCreator),
        );
        Ok(Self::fromIndexingWriter(base, doNotWriteGenotypes))
    }
    pub fn fromIndexingWriter(base: Base<W, I>, doNotWriteGenotypes: bool) -> Self {
        Self {
            base,
            header: None,
            contigs: HashMap::new(),
            dictionary: HashMap::new(),
            no_genotypes: doNotWriteGenotypes,
            encoder: BCF2Encoder::new(),
            fields: BCF2FieldWriterManager::new(),
            last_input_header: None,
            written: false,
            closed: false,
        }
    }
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
    pub fn getHeader(&self) -> Option<&VCFHeader> {
        self.header.as_deref()
    }

    fn prepare_header(&mut self, header: &VCFHeader) -> Result<(), Error> {
        if self.written {
            return Err(state("The header cannot be modified after the header or variants have been written to the output stream."));
        }
        let sorted = header.getMetaDataInSortedOrder()?;
        let active = Arc::new(if self.no_genotypes {
            VCFHeader::fromMetaData(sorted)
        } else {
            VCFHeader::fromMetaDataAndSamples(sorted, header.getGenotypeSamples().to_vec())?
        });
        self.header = Some(active.clone());
        let contigs = active.getContigLines();
        if contigs.is_empty() {
            return Err(state("Cannot write BCF2 file with missing contig lines"));
        }
        for (offset, line) in contigs.into_iter().enumerate() {
            self.contigs.insert(line.getID().to_owned(), offset as i32);
        }
        for (offset, key) in Utils::makeDictionary(&active).into_iter().enumerate() {
            self.dictionary.insert(key, offset as i32);
        }
        self.fields
            .setup(active, &mut self.encoder, &self.dictionary)
    }
    fn write_header_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        BCFVersion::new(Self::MAJOR_VERSION, Self::MINOR_VERSION).write(&mut self.base)?;
        self.base.write_all(&(bytes.len() as i32).to_le_bytes())?;
        self.base.write_all(bytes)
    }
    fn lazy_data(
        &mut self,
        vc: &VariantContext,
        header: &VCFHeader,
    ) -> Result<Option<Arc<BCF2LazyData>>, Error> {
        let genotypes = vc.getGenotypes();
        if genotypes.isLazyWithData() {
            if let Some(raw) = genotypes.getUnparsedGenotypeData::<BCF2LazyData>() {
                let safe = match &self.last_input_header {
                    Some((old, safe)) if Arc::ptr_eq(old, &raw.header) => *safe,
                    _ => {
                        let safe = Utils::headerLinesAreOrderedConsistently(header, &raw.header);
                        self.last_input_header = Some((raw.header.clone(), safe));
                        safe
                    }
                };
                if safe {
                    return Ok(Some(raw));
                }
            }
            genotypes.decode()?;
        }
        Ok(None)
    }
    fn encode_refs<'a>(
        &mut self,
        strings: impl IntoIterator<Item = Option<&'a str>>,
    ) -> Result<(), Error> {
        let mut offsets = Vec::new();
        for key in strings {
            let offset = key
                .and_then(|name| self.dictionary.get(name))
                .ok_or_else(|| {
                    let key = key.unwrap_or("null");
                    state(format!(
                        "Format error: could not find string {key} in header as required by BCF"
                    ))
                })?;
            offsets.push(*offset);
        }
        let ty = Utils::determineIntegerTypeList(&offsets)?;
        let values: Vec<_> = offsets.into_iter().map(Value::Integer).collect();
        self.encoder.encodeTypedList(&values, ty)
    }
    fn sites(
        &mut self,
        vc: &VariantContext,
        header: &VCFHeader,
    ) -> Result<(usize, Option<Vec<String>>), Error> {
        let &contig = self.contigs.get(vc.getContig()).ok_or_else(|| Error::null(
            "Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"java.util.Map.get(Object)\" is null"
        ))?;
        if contig == -1 {
            return Err(state(format!(
                "Contig {} not found in sequence dictionary from reference",
                vc.getContig()
            )));
        }
        self.encoder.encodeRawInt(contig, Type::INT32)?;
        self.encoder
            .encodeRawInt(vc.getStart().wrapping_sub(1), Type::INT32)?;
        let len = vc.getEnd().wrapping_sub(vc.getStart()).wrapping_add(1);
        self.encoder.encodeRawInt(len, Type::INT32)?;
        if vc.hasLog10PError() {
            self.encoder.encodeRawFloat(vc.getPhredScaledQual())?;
        } else {
            self.encoder.encodeRawMissingValue(Type::FLOAT)?;
        }
        let (fields, keys) = match self.lazy_data(vc, header)? {
            Some(data) => (data.nGenotypeFields, None),
            None => {
                let keys = vc.calcVCFGenotypeKeys(header)?;
                (keys.len() as i32, Some(keys))
            }
        };
        let info = vc.getAttributes().len() as i32;
        self.encoder
            .encodeRawInt((vc.getNAlleles() << 16) | (info & 0xffff), Type::INT32)?;
        // Preserve HTSJDK 5's 20-bit sample mask.
        self.encoder.encodeRawInt(
            (fields << 24) | (header.getNGenotypeSamples() & 0x000f_ffff),
            Type::INT32,
        )?;
        self.encoder.encodeTypedString(vc.getID())?;
        for allele in vc.getAlleles() {
            self.encoder.encodeTypedString(allele.getDisplayBases())?;
        }
        if vc.isFiltered() {
            self.encode_refs(vc.filter_values())?;
        } else if vc.filtersWereApplied() {
            self.encode_refs([Some(C::PASSES_FILTERS_v4)])?;
        } else {
            self.encoder.encodeTypedMissing(Type::INT8)?;
        }
        for key in vc.info_order.iter() {
            let writer = self
                .fields
                .getSiteFieldWriter(key)
                .ok_or_else(|| unknown_field(vc, key, "INFO"))?;
            writer.start(&mut self.encoder, vc)?;
            writer.site(&mut self.encoder, vc)?;
            writer.done(&mut self.encoder, vc)?;
        }
        Ok((self.encoder.pending_record().len(), keys))
    }
    fn samples(
        &mut self,
        vc: &VariantContext,
        header: &VCFHeader,
        private_keys: Option<Vec<String>>,
    ) -> Result<(), Error> {
        // Fully decoding a text record builds a private genotype context.
        // Its calls have no preinstalled name map. When their order agrees
        // with the unique header names, visit them directly for every field.
        let names = header.getGenotypeSamples();
        let calls = vc.getGenotypes();
        let in_order = private_keys.is_some()
            && calls.size() as usize == names.len()
            && calls
                .iterator()?
                .zip(names)
                .all(|(g, name)| g.getSampleName() == Some(name.as_str()));
        let keys = match private_keys {
            Some(keys) => keys,
            None => vc.calcVCFGenotypeKeys(header)?,
        };
        for key in keys {
            let writer = self
                .fields
                .getGenotypeFieldWriter(&key)
                .ok_or_else(|| unknown_field(vc, &key, "FORMAT"))?;
            writer.start(&mut self.encoder, vc)?;
            if in_order {
                for g in calls.iterator()? {
                    writer.addGenotype(&mut self.encoder, vc, g)?;
                }
            } else {
                for sample in names {
                    let missing;
                    let g = match vc.getGenotype(sample.as_str())? {
                        Some(g) => g.as_ref(),
                        None => {
                            missing = GenotypeBuilder::createMissing(
                                sample,
                                writer.getValuesPerGenotype(),
                            )?;
                            &missing
                        }
                    };
                    writer.addGenotype(&mut self.encoder, vc, g)?;
                }
            }
            writer.done(&mut self.encoder, vc)?;
        }
        Ok(())
    }
    fn write_block(base: &mut Base<W, I>, site: &[u8], samples: &[u8]) -> io::Result<()> {
        base.write_all(&(site.len() as i32).to_le_bytes())?;
        base.write_all(&(samples.len() as i32).to_le_bytes())?;
        base.write_all(site)?;
        base.write_all(samples)
    }
}

impl<W: Write, I: IndexCreator> VariantContextWriter for BCF2Writer<W, I> {
    fn writeHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.setHeader(header)?;
        let active = self.getHeader().expect("header installed");
        let mut text = String::new();
        VCFWriter::writeHeaderTo(
            active,
            &mut text,
            VCFWriter::getVersionLine(),
            "BCF2 stream",
        )?;
        text.push('\0');
        self.write_header_bytes(text.as_bytes()).map_err(|e| {
            io::Error::other(RuntimeIOException::withMessageAndCause(
                "BCF2 stream: Got IOException while trying to write BCF2 header",
                e,
            ))
        })?;
        self.written = true;
        Ok(())
    }
    fn setHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.prepare_header(header).map_err(io::Error::other)
    }
    fn copyBCF(&mut self, input: BCFCopyReader) -> io::Result<()> {
        let output = self.header.clone();
        let enabled = self.written
            && !self.closed
            && !self.no_genotypes
            && self.encoder.pending_record().is_empty();
        input.copy(
            self,
            output.as_deref().filter(|_| enabled),
            |writer, record| {
                writer.base.addFeature(&record)?;
                let result = Self::write_block(&mut writer.base, &record.site, &record.calls);
                result.map_err(|e| {
                    io::Error::other(RuntimeIOException::withMessageAndCause(
                        format!("Error writing record to BCF2 file: {}", record.describe()),
                        e,
                    ))
                })
            },
        )
    }
    fn add(&mut self, vc: VariantContext) -> io::Result<()> {
        let vc = if self.no_genotypes {
            VariantContextBuilder::fromVariant(&vc)
                .noGenotypes()
                .make()
                .map_err(io::Error::other)?
        } else {
            vc
        };
        let header = self.header.clone().ok_or_else(|| io::Error::other(Error::null(
            "Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"java.util.Map.get(Object)\" is null"
        )))?;
        // fullyDecode would clone every attribute of an already decoded
        // record. The writer can consume its owned record directly.
        let private_calls = !vc.isFullyDecoded();
        let vc = if private_calls {
            vc.fullyDecode(&header, false).map_err(io::Error::other)?
        } else {
            vc
        };
        self.base.add(&vc)?;
        let (split, keys) = self.sites(&vc, &header).map_err(io::Error::other)?;
        // Already-decoded inputs may have mutable maps shared with a caller
        // or a custom sample lookup. Keep both original lookups for them.
        let private_keys = if private_calls { keys } else { None };
        let raw = self
            .lazy_data(&vc, &header)
            .and_then(|raw| {
                if raw.is_none() {
                    self.samples(&vc, &header, private_keys)?;
                }
                Ok(raw)
            })
            .map_err(|e| {
                // Previously the site snapshot reset the encoder before
                // samples were written. Retain only partial sample bytes.
                self.encoder.pending_record().drain(..split);
                io::Error::other(e)
            })?;
        let pending = self.encoder.pending_record();
        let (site, encoded) = pending.split_at(split);
        let samples = raw.as_ref().map_or(encoded, |data| data.bytes.as_slice());
        let result = Self::write_block(&mut self.base, site, samples);
        pending.clear();
        result.map_err(|e| {
            io::Error::other(RuntimeIOException::withMessageAndCause(
                format!(
                    "Error writing record to BCF2 file: {}",
                    vc.toString().unwrap_or_default()
                ),
                e,
            ))
        })?;
        self.written = true;
        vc.recycleInfoKeys();
        Ok(())
    }
    fn checkError(&self) -> bool {
        self.base.checkError()
    }
    fn close(&mut self) -> io::Result<()> {
        if !self.closed {
            self.base.flush().map_err(|_| {
                io::Error::other(RuntimeIOException::withMessage("Failed to flush BCF2 file"))
            })?;
            self.base.close()?;
            self.closed = true;
        }
        Ok(())
    }
}
