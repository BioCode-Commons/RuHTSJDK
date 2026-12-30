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

//! Standard INFO and FORMAT declarations from HTSJDK 5.0.0.
//! HTSJDK returns singleton declarations for repairs and standard lookups.
//! A Number promotion on any of these aliases persists in this registry.
//! Use an independent VCFStandardRegistry for isolated processing jobs.
//! Provenance edits on an owned clone (Source or Version) remain local.
#![allow(non_snake_case)]
use super::{
    VCFCompoundHeaderLine, VCFConstants as C, VCFFormatHeaderLine as Format, VCFHeader,
    VCFHeaderLineCount as Count, VCFHeaderLineError as Error, VCFHeaderLineType as Type,
    VCFHeaderVersion as Version, VCFInfoHeaderLine as Info, VCFMetadataLine as Line,
};
use crate::htsjdk::tribble::TribbleException;
use std::{collections::HashSet, sync::LazyLock};

fn formats() -> [Format; 8] {
    [
        Format::new(C::GENOTYPE_KEY,1,Type::String,"Genotype"),
        Format::new(C::GENOTYPE_QUALITY_KEY,1,Type::Integer,"Genotype Quality"),
        Format::new(C::DEPTH_KEY,1,Type::Integer,"Approximate read depth (reads with MQ=255 or with bad mates are filtered)"),
        Format::new(C::GENOTYPE_PL_KEY,Count::G,Type::Integer,"Normalized, Phred-scaled likelihoods for genotypes as defined in the VCF specification"),
        Format::new(C::GENOTYPE_ALLELE_DEPTHS,Count::R,Type::Integer,"Allelic depths for the ref and alt alleles in the order listed"),
        Format::new(C::GENOTYPE_FILTER_KEY,Count::UNBOUNDED,Type::String,"Genotype-level filter"),
        Format::new(C::PHASE_SET_KEY,1,Type::Integer,"Phasing set (typically the position of the first variant in the set)"),
        Format::new(C::PHASE_QUALITY_KEY,1,Type::Float,"Read-backed phasing quality"),
    ].map(|line| line.expect("valid standard FORMAT declaration"))
}
fn infos() -> [Info; 10] {
    [
        Info::new(
            C::END_KEY,
            1,
            Type::Integer,
            "Stop position of the interval",
        ),
        Info::new(C::DBSNP_KEY, 0, Type::Flag, "dbSNP Membership"),
        Info::new(
            C::DEPTH_KEY,
            1,
            Type::Integer,
            "Approximate read depth; some reads may have been filtered",
        ),
        Info::new(C::STRAND_BIAS_KEY, 1, Type::Float, "Strand Bias"),
        Info::new(
            C::ALLELE_FREQUENCY_KEY,
            Count::A,
            Type::Float,
            "Allele Frequency, for each ALT allele, in the same order as listed",
        ),
        Info::new(
            C::ALLELE_COUNT_KEY,
            Count::A,
            Type::Integer,
            "Allele count in genotypes, for each ALT allele, in the same order as listed",
        ),
        Info::new(
            C::ALLELE_NUMBER_KEY,
            1,
            Type::Integer,
            "Total number of alleles in called genotypes",
        ),
        Info::new(
            C::MAPPING_QUALITY_ZERO_KEY,
            1,
            Type::Integer,
            "Total Mapping Quality Zero Reads",
        ),
        Info::new(
            C::RMS_MAPPING_QUALITY_KEY,
            1,
            Type::Float,
            "RMS Mapping Quality",
        ),
        Info::new(C::SOMATIC_KEY, 0, Type::Flag, "Somatic event"),
    ]
    .map(|line| line.expect("valid standard INFO declaration"))
}

fn missing(id: &str) -> Error {
    TribbleException::new(format!(
        "Couldn't find a standard VCF header line for field {id}"
    ))
    .into()
}

// INFO and FORMAT have independent ID namespaces. Keep each small table in
// definition order and reject duplicate registrations before mutating it.
#[derive(Debug)]
struct Standards<T>(Vec<T>);

impl<T: std::ops::Deref<Target = VCFCompoundHeaderLine>> Standards<T> {
    fn add(&mut self, line: T) -> Result<(), Error> {
        if self.0.iter().any(|x| x.getID() == line.getID()) {
            return Err(TribbleException::new(format!(
                "Attempting to add multiple standard header lines for ID {}",
                line.getID()
            ))
            .into());
        }
        self.0.push(line);
        Ok(())
    }

    fn get(&self, id: &str, throw_error_for_missing: bool) -> Result<Option<&T>, Error> {
        let line = self.0.iter().find(|x| x.getID() == id);
        if throw_error_for_missing && line.is_none() {
            return Err(missing(id));
        }
        Ok(line)
    }

    fn addToHeader(
        &self,
        header: &mut Vec<Line>,
        ids: impl IntoIterator<Item = impl AsRef<str>>,
        throw_error_for_missing: bool,
    ) -> Result<HashSet<String>, Error>
    where
        T: Clone + Into<Line> + std::ops::DerefMut,
    {
        let mut absent = HashSet::new();
        for id in ids {
            let id = id.as_ref();
            if let Some(standard) = self.get(id, throw_error_for_missing)? {
                let mut stored = standard.clone();
                stored.snapshot_standard_count();
                let line = stored.into();
                // Entries inserted before an in-place Number promotion
                // retain their old hash in Java. A subsequent
                // insertion sees the new count and can add that line once.
                if !header.iter().any(|old| {
                    old.sameSetEntry(&line)
                        && match old {
                            Line::Info(x) => x.standard_count_unchanged(),
                            Line::Format(x) => x.standard_count_unchanged(),
                            _ => false,
                        }
                }) {
                    header.push(line);
                }
            } else {
                absent.insert(id.to_owned());
            }
        }
        Ok(absent)
    }
}
fn needs_repair(line: &VCFCompoundHeaderLine, standard: &VCFCompoundHeaderLine) -> bool {
    // A description mismatch alone never triggers repair. Only fixed
    // cardinalities compare their integer counts.
    line.getCountType() != standard.getCountType()
        || line.getType() != standard.getType()
        || (line.isFixedCount() && line.getCount().ok() != standard.getCount().ok())
}

/// An independent set of standard lines, analogous to the static state
/// visible to one Java class loader. A fresh instance starts with the 5.0.0
/// definitions even when an earlier job promoted counts to unbounded.
#[derive(Debug)]
pub struct VCFStandardRegistry {
    formats: Standards<Format>,
    infos: Standards<Info>,
}
impl Default for VCFStandardRegistry {
    fn default() -> Self {
        Self::new()
    }
}
impl VCFStandardRegistry {
    pub fn new() -> Self {
        let formats = formats();
        let infos = infos();
        let mut registry = Self {
            formats: Standards(Vec::with_capacity(formats.len())),
            infos: Standards(Vec::with_capacity(infos.len())),
        };
        for line in formats {
            registry
                .registerStandardFormat(line)
                .expect("unique standard FORMAT IDs");
        }
        for line in infos {
            registry
                .registerStandardInfo(line)
                .expect("unique standard INFO IDs");
        }
        registry
    }
    fn registerStandardInfo(&mut self, mut line: Info) -> Result<(), Error> {
        line.share_standard_count();
        self.infos.add(line)
    }
    fn registerStandardFormat(&mut self, mut line: Format) -> Result<(), Error> {
        line.share_standard_count();
        self.formats.add(line)
    }
    pub fn getFormatLine(&self, id: &str) -> Result<&Format, Error> {
        self.formats.get(id, false)?.ok_or_else(|| missing(id))
    }
    pub fn getFormatLineWithPolicy(
        &self,
        id: &str,
        throwErrorForMissing: bool,
    ) -> Result<Option<&Format>, Error> {
        self.formats.get(id, throwErrorForMissing)
    }
    pub fn getInfoLine(&self, id: &str) -> Result<&Info, Error> {
        self.infos.get(id, false)?.ok_or_else(|| missing(id))
    }
    pub fn getInfoLineWithPolicy(
        &self,
        id: &str,
        throwErrorForMissing: bool,
    ) -> Result<Option<&Info>, Error> {
        self.infos.get(id, throwErrorForMissing)
    }
    /// A Vec holds the ordered header set. Earlier insertions survive an
    /// error when strict lookup encounters a missing ID.
    pub fn addStandardFormatLines(
        &self,
        headerLines: &mut Vec<Line>,
        throwErrorForMissing: bool,
        ids: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<HashSet<String>, Error> {
        self.formats
            .addToHeader(headerLines, ids, throwErrorForMissing)
    }
    pub fn addStandardInfoLines(
        &self,
        headerLines: &mut Vec<Line>,
        throwErrorForMissing: bool,
        ids: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<HashSet<String>, Error> {
        self.infos
            .addToHeader(headerLines, ids, throwErrorForMissing)
    }
    pub fn repairStandardHeaderLines(&self, oldHeader: &VCFHeader) -> Result<VCFHeader, Error> {
        let mut lines = oldHeader.getMetaDataInInputOrder();
        for line in &mut lines {
            match line {
                Line::Info(info) => {
                    if let Some(standard) = self.getInfoLineWithPolicy(info.getID(), false)? {
                        if needs_repair(info, standard) {
                            *info = standard.clone();
                        }
                    }
                }
                Line::Format(format) => {
                    if let Some(standard) = self.getFormatLineWithPolicy(format.getID(), false)? {
                        if needs_repair(format, standard) {
                            *format = standard.clone();
                        }
                    }
                }
                _ => {}
            }
        }
        let mut repaired =
            VCFHeader::fromMetaDataAndSamples(lines, oldHeader.getGenotypeSamples().to_vec())?;
        if let Some(v) = oldHeader
            .getVCFHeaderVersion()
            .filter(|v| *v >= Version::VCF4_3)
        {
            repaired.setVCFHeaderVersion(v)?;
        }
        Ok(repaired)
    }
}

static STANDARD: LazyLock<VCFStandardRegistry> = LazyLock::new(VCFStandardRegistry::new);

/// The default entry points share a process-wide registry.
pub struct VCFStandardHeaderLines;
impl VCFStandardHeaderLines {
    pub fn registry() -> &'static VCFStandardRegistry {
        &STANDARD
    }
    pub fn getInfoLine(id: &str) -> Result<&'static Info, Error> {
        STANDARD.getInfoLine(id)
    }
    pub fn getFormatLine(id: &str) -> Result<&'static Format, Error> {
        STANDARD.getFormatLine(id)
    }
    pub fn getInfoLineWithPolicy(
        id: &str,
        throwErrorForMissing: bool,
    ) -> Result<Option<&'static Info>, Error> {
        STANDARD.getInfoLineWithPolicy(id, throwErrorForMissing)
    }
    pub fn getFormatLineWithPolicy(
        id: &str,
        throwErrorForMissing: bool,
    ) -> Result<Option<&'static Format>, Error> {
        STANDARD.getFormatLineWithPolicy(id, throwErrorForMissing)
    }
    pub fn addStandardInfoLines(
        headerLines: &mut Vec<Line>,
        throwErrorForMissing: bool,
        ids: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<HashSet<String>, Error> {
        STANDARD.addStandardInfoLines(headerLines, throwErrorForMissing, ids)
    }
    pub fn addStandardFormatLines(
        headerLines: &mut Vec<Line>,
        throwErrorForMissing: bool,
        ids: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<HashSet<String>, Error> {
        STANDARD.addStandardFormatLines(headerLines, throwErrorForMissing, ids)
    }
    pub fn repairStandardHeaderLines(oldHeader: &VCFHeader) -> Result<VCFHeader, Error> {
        STANDARD.repairStandardHeaderLines(oldHeader)
    }
}
