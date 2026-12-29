/*
 * Copyright (c) 2019 The Broad Institute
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
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY ErrorKind::InvalidData,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! CRAM read-feature construction, CIGAR reconstruction and reference decoding.
//! Lists preserve feature order, including multiple operations at one read position.
//! The two restoration paths intentionally differ in their treatment of overlaps.
#![allow(non_snake_case)]
use super::{CRAMConversionError, SubstitutionMatrix};
use crate::htsjdk::samtools::{
    cram::{
        build::{CRAMReferenceRegion, Utils},
        encoding::readfeatures::*,
        thrown,
    },
    Cigar, CigarElement, CigarOperator as Op, SAMRecord, SAMRecordError,
};
use std::{
    fmt::Write,
    io::{self, ErrorKind},
};

macro_rules! features {
    ($($ty:ident),+ $(,)?) => {
        /// The twelve concrete payloads of the HTSJDK ReadFeature interface.
        #[derive(Debug,Clone)]
        pub enum CRAMReadFeature { $($ty($ty)),+ }
        $(impl From<$ty> for CRAMReadFeature {
            fn from(value:$ty)->Self {Self::$ty(value)}
        })+
        impl CRAMReadFeature {
            pub fn getOperator(&self)->i8 {match self {$(Self::$ty(v)=>v.getOperator()),+}}
            pub fn getPosition(&self)->i32 {match self {$(Self::$ty(v)=>v.getPosition()),+}}
            pub fn hashCode(&self)->i32 {match self {$(Self::$ty(v)=>v.hashCode()),+}}
            pub fn equals(&self,other:&Self)->bool {
                match (self,other) {
                    $((Self::$ty(a),Self::$ty(b))=>a.equals(b),)+
                    _=>false,
                }
            }
        }
        impl ReadFeature for CRAMReadFeature {
            fn getPosition(&self)->i32 { self.getPosition() }
            fn getOperator(&self)->i8 { self.getOperator() }
        }
    }
}
features!(
    BaseQualityScore,
    Bases,
    Deletion,
    HardClip,
    InsertBase,
    Insertion,
    Padding,
    ReadBase,
    RefSkip,
    Scores,
    SoftClip,
    Substitution
);
use CRAMReadFeature as Feature;

#[derive(Debug, Clone)]
pub struct DecodeResult {
    pub readBases: Vec<u8>,
    pub cigar: Cigar,
    pub mdString: Option<String>,
    pub nmCount: i32,
}

#[derive(Default, Clone, Debug)]
pub struct CRAMRecordReadFeatures {
    read_features: Vec<Feature>,
}
impl CRAMRecordReadFeatures {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn fromReadFeatures(features: Vec<Feature>) -> Self {
        Self {
            read_features: features,
        }
    }
    pub fn fromOptionalReadFeatures(features: Option<Vec<Feature>>) -> io::Result<Self> {
        Ok(Self::fromReadFeatures(features.ok_or_else(|| {
            thrown::argument(ErrorKind::InvalidData, "object cannot be null.")
        })?))
    }
    pub fn getReadFeaturesList(&self) -> &[Feature] {
        &self.read_features
    }
    pub fn getReadFeaturesListMut(&mut self) -> &mut Vec<Feature> {
        &mut self.read_features
    }

    /// The reference is the complete contig. The supplied read bases should
    /// already use BAM's uppercase alphabet. An absent sequence expands to Ns.
    pub fn fromSAMRecord(
        record: &SAMRecord,
        bam_bases: &[u8],
        reference: &[u8],
    ) -> Result<Self, CRAMConversionError> {
        Self::from_window(record, bam_bases, reference, record.getAlignmentStart())
    }

    // Equivalence: EQH-CRAM-PIECES
    pub(super) fn from_window(
        record: &SAMRecord,
        bam_bases: &[u8],
        reference: &[u8],
        comparison_start: i32,
    ) -> Result<Self, CRAMConversionError> {
        let cigar = record.getCigar()?;
        let missing;
        let bases = if bam_bases.is_empty() {
            let length = cigar.getReadLength();
            SAMRecordError::check_array(length.max(0))?;
            missing = filled(length, b'N')?;
            &missing[..]
        } else {
            bam_bases
        };
        let mut out = Self::new();
        let features = &mut out.read_features;
        let mut pos = 0i32;
        let mut offset = 0i32;
        for element in cigar.getCigarElements() {
            let n = element.getLength();
            let op = element.getOperator();
            let p = pos.wrapping_add(1);
            match op {
                Op::D => features.push(Deletion::new(p, n).into()),
                Op::N => features.push(RefSkip::new(p, n).into()),
                Op::P => features.push(Padding::new(p, n).into()),
                Op::H => features.push(HardClip::new(p, n).into()),
                Op::S | Op::I => {
                    SAMRecordError::check_array(n.max(0))?;
                    if op == Op::I {
                        // For each base an InsertBase and the reference to it in the list.
                        SAMRecordError::check_objects((24 + 4) * n.max(0) as u64)?;
                    }
                    let mut fragment = filled(n, 0)?;
                    let size = n.min((bases.len() as i32).wrapping_sub(pos));
                    arraycopy(bases, pos, &mut fragment, 0, size)?;
                    if op == Op::S {
                        features.push(SoftClip::new(p, fragment).into());
                    } else {
                        for (i, b) in fragment.into_iter().enumerate() {
                            features
                                .push(InsertBase::new(p.wrapping_add(i as i32), b as i8).into());
                        }
                    }
                }
                Op::M | Op::X | Op::EQ => Self::add_mismatches(
                    reference,
                    comparison_start,
                    features,
                    pos,
                    offset,
                    n,
                    bases,
                    record.tryGetBaseQualities()?,
                    record.isNullQualitiesSentinel(),
                )?,
            }
            if op.consumesReadBases() {
                pos = pos.wrapping_add(n);
            }
            if op.consumesReferenceBases() {
                offset = offset.wrapping_add(n);
            }
        }
        Ok(out)
    }

    /// Empty qualities represent SAMRecord.NULL_QUALS. A null qualities
    /// array is distinct and is only accessed if a ReadBase feature is needed.
    #[allow(clippy::too_many_arguments)]
    pub fn addMismatchReadFeatures(
        reference: &[u8],
        alignment_start: i32,
        features: &mut Vec<Feature>,
        from_pos: i32,
        alignment_offset: i32,
        count: i32,
        bases: &[u8],
        qualities: Option<&[u8]>,
    ) -> Result<(), CRAMConversionError> {
        Self::add_mismatches(
            reference,
            alignment_start,
            features,
            from_pos,
            alignment_offset,
            count,
            bases,
            qualities,
            matches!(qualities, Some([])),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn add_mismatches(
        reference: &[u8],
        alignment_start: i32,
        features: &mut Vec<Feature>,
        from_pos: i32,
        alignment_offset: i32,
        count: i32,
        bases: &[u8],
        qualities: Option<&[u8]>,
        missing_qualities: bool,
    ) -> Result<(), CRAMConversionError> {
        let start = alignment_start
            .wrapping_add(alignment_offset)
            .wrapping_sub(1);
        if exact_run(bases, from_pos, reference, start, count) {
            return Ok(());
        }
        for i in 0..count {
            let index = from_pos.wrapping_add(i);
            let pos = index.wrapping_add(1);
            let raw = reference_at(Some(reference), start.wrapping_add(i))
                .map_err(|e| SAMRecordError::Index(e.to_string()))?;
            let base = at(bases, index).map_err(|e| SAMRecordError::Index(e.to_string()))?;
            if base == raw {
                continue;
            }
            if b"ACGTN".contains(&base) && b"ACGTN".contains(&raw) {
                features.push(Substitution::fromBases(pos, base as i8, raw as i8).into());
            } else {
                let q = qualities.ok_or_else(|| {
                    SAMRecordError::NullPointer(
                        "Cannot invoke \"Object.equals(Object)\" because \"baseQualities\" is null"
                            .into(),
                    )
                })?;
                let score = if missing_qualities {
                    -1
                } else {
                    at(q, index).map_err(|e| SAMRecordError::Index(e.to_string()))? as i8
                };
                features.push(ReadBase::new(pos, base as i8, score).into());
            }
        }
        Ok(())
    }
    pub fn getAlignmentEnd(&self, start: i32, length: i32) -> io::Result<i32> {
        let mut span = length;
        for feature in &self.read_features {
            match feature {
                Feature::InsertBase(_) => span = span.wrapping_sub(1),
                Feature::Insertion(v) => span = span.wrapping_sub(insertion(v)?.len() as i32),
                Feature::SoftClip(v) => span = span.wrapping_sub(clip(v)?.len() as i32),
                Feature::Deletion(v) => span = span.wrapping_add(v.getLength()),
                Feature::RefSkip(v) => span = span.wrapping_add(v.getLength()),
                _ => (),
            }
        }
        Ok(start.wrapping_add(span).wrapping_sub(1))
    }
    pub fn getCigarForReadFeatures(&self, length: i32) -> io::Result<Cigar> {
        let mut state = CigarState::new();
        for feature in &self.read_features {
            state.gap(feature.getPosition())?;
            state.add(feature)?;
        }
        state.finish(length, false)
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into().is_some_and(|other| {
            self.read_features.len() == other.read_features.len()
                && self
                    .read_features
                    .iter()
                    .zip(&other.read_features)
                    .all(|(a, b)| a.equals(b))
        })
    }
    pub fn hashCode(&self) -> i32 {
        self.read_features
            .iter()
            .fold(1i32, |h, f| h.wrapping_mul(31).wrapping_add(f.hashCode()))
    }

    /// The legacy decoder writes ReadBase and Bases features in a second pass.
    /// None takes Java's null-list path, distinct from Some(&[]) at reference ends.
    pub fn restoreReadBases(
        features: Option<&[Feature]>,
        unknown: bool,
        start: i32,
        length: i32,
        region: &CRAMReferenceRegion<'_>,
        matrix: &SubstitutionMatrix,
    ) -> io::Result<Vec<u8>> {
        if unknown || length == 0 {
            return Ok(Vec::new());
        }
        let mut bases = filled(length, 0)?;
        let reference = region.getCurrentReferenceBases();
        let offset = region.getRegionStart();
        let align = start.wrapping_sub(1);
        let mut rp = align.wrapping_sub(offset);
        let mut pos = 0i32;
        let Some(list) = features else {
            let r = reference.ok_or_else(|| {
                let text = "Cannot read the array length because \"referenceBases\" is null";
                thrown::null_pointer(ErrorKind::InvalidData, text)
            })?;
            let end = (r.len() as i32).wrapping_add(offset);
            let n = if end < align.wrapping_add(length) {
                bases.fill(b'N');
                length.min(end.wrapping_sub(align))
            } else {
                length
            };
            arraycopy(r, rp, &mut bases, 0, n)?;
            return normalize(bases);
        };
        for f in list {
            while pos.wrapping_add(1) < f.getPosition() {
                put(&mut bases, pos, reference_at(reference, rp)?)?;
                pos = pos.wrapping_add(1);
                rp = rp.wrapping_add(1);
            }
            match f {
                Feature::Substitution(v) => {
                    let raw = Utils::normalizeBase(reference_at(reference, rp)?);
                    let base = matrix.base(raw as i8, v.getCode())?;
                    put(&mut bases, pos, base as u8)?;
                    pos = pos.wrapping_add(1);
                    rp = rp.wrapping_add(1);
                }
                Feature::Insertion(_) | Feature::SoftClip(_) | Feature::InsertBase(_) => {
                    for base in inserted(f)? {
                        put(&mut bases, pos, base)?;
                        pos = pos.wrapping_add(1);
                    }
                }
                Feature::Deletion(v) => rp = rp.wrapping_add(v.getLength()),
                Feature::RefSkip(v) => rp = rp.wrapping_add(v.getLength()),
                _ => (),
            }
        }
        if let Some(r) = reference {
            while pos < length && rp < (r.len() as i32) {
                put(&mut bases, pos, at(r, rp)?)?;
                pos += 1;
                rp += 1;
            }
        }
        for f in list {
            let p = f.getPosition().wrapping_sub(1);
            match f {
                Feature::ReadBase(v) => put(&mut bases, p, v.getBase() as u8)?,
                Feature::Bases(v) => {
                    let src = feature_bases(v)?;
                    arraycopy(src, 0, &mut bases, p, src.len() as i32)?;
                }
                _ => (),
            }
        }
        normalize(bases)
    }
    // Equivalence: EQH-CRAM-AHEAD
    /// Fused decoder. A missing read sequence suppresses base restoration and
    /// MD/NM calculation, but the CIGAR still reflects the supplied features.
    pub fn restoreBasesAndTags(
        features: Option<&[Feature]>,
        unknown: bool,
        start: i32,
        length: i32,
        region: &CRAMReferenceRegion<'_>,
        matrix: &SubstitutionMatrix,
        compute_md_nm: bool,
    ) -> io::Result<DecodeResult> {
        if length == 0 {
            return Ok(DecodeResult {
                readBases: Vec::new(),
                cigar: match_cigar(0)?,
                mdString: None,
                nmCount: -1,
            });
        }
        let mut md = MdState::new(compute_md_nm && !unknown);
        let reference = if unknown {
            None
        } else {
            region.getCurrentReferenceBases()
        };
        let mut rp = start.wrapping_sub(1).wrapping_sub(region.getRegionStart());
        let list = features.unwrap_or_default();
        let mut bases = Vec::new();
        if !unknown {
            let len = usize::try_from(length).map_err(|_| negative(length))?;
            bases.try_reserve_exact(len).map_err(io::Error::other)?;
        }
        if list.is_empty() {
            if !unknown {
                let r = reference.ok_or_else(null_reference)?;
                let n = length.min((r.len() as i32).wrapping_sub(rp).max(0));
                // Write the match straight into its final buffer. For a short
                // or invalid range keep the padding and arraycopy diagnostics.
                if n == length && rp >= 0 && r.len() <= i32::MAX as usize {
                    bases.extend_from_slice(&r[rp as usize..rp as usize + n as usize]);
                } else {
                    bases.resize(length as usize, b'N');
                    if n > 0 {
                        arraycopy(r, rp, &mut bases, 0, n)?;
                    }
                }
                if n == length && plain(&bases) {
                    md.matches(n);
                    return Ok(md.finish(bases, match_cigar(length)?));
                }
                for (i, base) in bases.iter_mut().enumerate() {
                    let raw = *base;
                    *base = bam(raw)?;
                    if i < n as usize {
                        md.compare(*base, raw);
                    }
                }
            }
            return Ok(md.finish(bases, match_cigar(length)?));
        }

        if !unknown {
            bases.resize(length as usize, 0);
        }
        let mut cigar = CigarState::new();
        let mut pos = 0i32;
        for feature in list {
            let feature_pos = feature.getPosition();
            if !unknown {
                let gap = feature_pos.wrapping_sub(1);
                if copy_plain(reference, rp, &mut bases, pos, gap) {
                    md.matches(gap - pos);
                    rp += gap - pos;
                    pos = gap;
                }
                while pos.wrapping_add(1) < feature_pos {
                    let r = reference.ok_or_else(null_reference)?;
                    // Inside a gap Java disables MD without flushing the run.
                    if rp >= r.len() as i32 {
                        md.active = false;
                    }
                    let raw = reference_at(reference, rp)?;
                    let base = bam(raw)?;
                    put(&mut bases, pos, base)?;
                    md.compare(base, raw);
                    pos = pos.wrapping_add(1);
                    rp = rp.wrapping_add(1);
                }
                if md.active && rp >= reference.ok_or_else(null_reference)?.len() as i32 {
                    md.stop();
                }
            }
            cigar.gap(feature_pos)?;
            if unknown {
                if let Feature::Bases(v) = feature {
                    feature_bases(v)?;
                }
                cigar.add(feature)?;
                continue;
            }
            match feature {
                Feature::Substitution(v) => {
                    let raw = reference_at(reference, rp)?;
                    let normal = Utils::normalizeBase(raw);
                    let read = matrix.base(normal as i8, v.getCode())?;
                    put(&mut bases, pos, bam(read as u8)?)?;
                    if md.active {
                        md.mismatch(raw);
                    }
                    pos = pos.wrapping_add(1);
                    rp = rp.wrapping_add(1);
                }
                Feature::ReadBase(v) => {
                    let base = bam(v.getBase() as u8)?;
                    put(&mut bases, pos, base)?;
                    if md.active {
                        md.compare(base, reference_at(reference, rp)?);
                    }
                    pos = pos.wrapping_add(1);
                    rp = rp.wrapping_add(1);
                }
                Feature::Bases(v) => {
                    for &read in feature_bases(v)? {
                        let base = bam(read)?;
                        put(&mut bases, pos, base)?;
                        if md.active {
                            md.compare(base, reference_at(reference, rp)?);
                        }
                        pos = pos.wrapping_add(1);
                        rp = rp.wrapping_add(1);
                    }
                }
                Feature::Insertion(_) | Feature::SoftClip(_) | Feature::InsertBase(_) => {
                    let origin = pos;
                    for base in inserted(feature)? {
                        put(&mut bases, pos, bam(base)?)?;
                        pos = pos.wrapping_add(1);
                    }
                    if md.active && !matches!(feature, Feature::SoftClip(_)) {
                        md.edits = md.edits.wrapping_add(pos.wrapping_sub(origin));
                    }
                }
                Feature::Deletion(v) => {
                    if md.active {
                        md.flush();
                        md.text.push('^');
                        for i in 0..v.getLength() {
                            md.text
                                .push(char::from(reference_at(reference, rp.wrapping_add(i))?));
                        }
                        md.edits = md.edits.wrapping_add(v.getLength());
                    }
                    rp = rp.wrapping_add(v.getLength());
                }
                Feature::RefSkip(v) => rp = rp.wrapping_add(v.getLength()),
                _ => (),
            }
            cigar.add(feature)?;
        }
        if !unknown {
            if copy_plain(reference, rp, &mut bases, pos, length) {
                md.matches(length - pos);
                pos = length;
            }
            while pos < length {
                let r = reference.ok_or_else(null_reference)?;
                if rp >= r.len() as i32 {
                    md.stop();
                    bases[pos as usize..].fill(b'N');
                    break;
                }
                let raw = at(r, rp)?;
                let base = bam(raw)?;
                put(&mut bases, pos, base)?;
                md.compare(base, raw);
                pos += 1;
                rp += 1;
            }
        }
        Ok(md.finish(bases, cigar.finish(length, true)?))
    }
}

struct CigarState {
    cigar: Cigar,
    op: Op,
    len: i32,
    pos: i32,
}
impl CigarState {
    fn new() -> Self {
        Self {
            cigar: Cigar::new(),
            op: Op::M,
            len: 0,
            pos: 1,
        }
    }
    fn push(&mut self) -> io::Result<()> {
        self.cigar.add(element(self.len, self.op)?);
        Ok(())
    }
    fn gap(&mut self, position: i32) -> io::Result<()> {
        let gap = position.wrapping_sub(self.pos.wrapping_add(self.len));
        if gap > 0 {
            if self.op == Op::M {
                self.len = self.len.wrapping_add(gap);
            } else {
                self.push()?;
                self.pos = self.pos.wrapping_add(self.len);
                self.len = gap;
            }
            self.op = Op::M;
        }
        Ok(())
    }
    fn add(&mut self, feature: &Feature) -> io::Result<()> {
        let (op, len) = match feature {
            Feature::Insertion(v) => (Op::I, insertion(v)?.len() as i32),
            Feature::SoftClip(v) => (Op::S, clip(v)?.len() as i32),
            Feature::HardClip(v) => (Op::H, v.getLength()),
            Feature::InsertBase(_) => (Op::I, 1),
            Feature::Deletion(v) => (Op::D, v.getLength()),
            Feature::RefSkip(v) => (Op::N, v.getLength()),
            Feature::Padding(v) => (Op::P, v.getLength()),
            Feature::Substitution(_) | Feature::ReadBase(_) => (Op::M, 1),
            Feature::Bases(_) | Feature::Scores(_) | Feature::BaseQualityScore(_) => return Ok(()),
        };
        if self.op != op {
            if self.len > 0 {
                self.push()?;
            }
            self.op = op;
            self.len = len;
            self.pos = feature.getPosition();
        } else {
            self.len = self.len.wrapping_add(len);
        }
        if !op.consumesReadBases() {
            self.pos = self.pos.wrapping_sub(len);
        }
        Ok(())
    }
    fn finish(mut self, length: i32, fused: bool) -> io::Result<Cigar> {
        if self.op != Op::M {
            if self.len > 0 || !fused {
                self.push()?;
            }
            let end = self.pos.wrapping_add(self.len);
            if length >= end {
                self.cigar
                    .add(element(length.wrapping_sub(end).wrapping_add(1), Op::M)?);
            }
        } else if length == 0 || length > self.pos.wrapping_sub(1) {
            let n = if length == 0 {
                self.len
            } else {
                length.wrapping_sub(self.pos).wrapping_add(1)
            };
            self.cigar.add(element(n, Op::M)?);
        }
        if self.cigar.isEmpty() {
            match_cigar(length)
        } else {
            Ok(self.cigar)
        }
    }
}
fn match_cigar(length: i32) -> io::Result<Cigar> {
    Ok(Cigar::fromCigarElements(vec![element(length, Op::M)?]))
}

fn element(length: i32, op: Op) -> io::Result<CigarElement> {
    CigarElement::new(length, op).map_err(|text| thrown::argument(ErrorKind::InvalidData, text))
}

struct MdState {
    enabled: bool,
    active: bool,
    text: String,
    run: i32,
    edits: i32,
}
impl MdState {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            active: enabled,
            text: String::new(),
            run: 0,
            edits: 0,
        }
    }
    fn flush(&mut self) {
        let _ = write!(self.text, "{}", self.run);
        self.run = 0;
    }
    fn stop(&mut self) {
        if self.active {
            self.flush();
            self.active = false;
        }
    }
    fn mismatch(&mut self, raw: u8) {
        self.flush();
        self.text.push(char::from(raw));
        self.edits = self.edits.wrapping_add(1);
    }
    fn compare(&mut self, base: u8, raw: u8) {
        if !self.active {
            return;
        }
        if bases_equal(base, raw) || base == 0 {
            self.run = self.run.wrapping_add(1);
        } else {
            self.mismatch(raw);
        }
    }
    // Equivalence: EQH-CRAM-STRETCHES
    /// `compare` for `n` equal bases.
    fn matches(&mut self, n: i32) {
        if self.active {
            self.run = self.run.wrapping_add(n);
        }
    }
    fn finish(mut self, bases: Vec<u8>, cigar: Cigar) -> DecodeResult {
        self.stop();
        DecodeResult {
            readBases: bases,
            cigar,
            mdString: self.enabled.then_some(self.text),
            nmCount: if self.enabled { self.edits } else { -1 },
        }
    }
}
// Equivalence: EQH-CRAM-STRETCHES
/// Whether `bam` changes none of these reference bases, and each is equal to itself.
fn plain(bases: &[u8]) -> bool {
    let other = |b: &u8| !matches!(b, b'A' | b'C' | b'G' | b'T' | b'N');
    !bases.iter().fold(false, |found, b| found | other(b))
}
// Equivalence: EQH-CRAM-STRETCHES
/// Copy the reference from `rp` on to the bases from `pos` to `end`, where the read has no feature.
/// The result is false, and nothing was done, if the positions are not all inside of both, or if
/// a base is not `plain`.
fn copy_plain(reference: Option<&[u8]>, rp: i32, bases: &mut [u8], pos: i32, end: i32) -> bool {
    let range = |start: i32, n: i32| {
        let start = usize::try_from(start).ok()?;
        Some(start..start.checked_add(usize::try_from(n).ok()?)?)
    };
    let mut copy = || {
        let n = end.checked_sub(pos).filter(|&n| n > 0)?;
        let source = reference?.get(range(rp, n)?).filter(|bases| plain(bases))?;
        bases.get_mut(range(pos, n)?)?.copy_from_slice(source);
        Some(())
    };
    copy().is_some()
}
fn null_reference() -> io::Error {
    let text = "Cannot read the array length because \"refBases\" is null";
    thrown::null_pointer(ErrorKind::InvalidData, text)
}
fn insertion(v: &Insertion) -> io::Result<&[u8]> {
    v.getSequence().ok_or_else(|| thrown::null_pointer(ErrorKind::InvalidData, "Cannot read the array length because the return value of \"htsjdk.samtools.cram.encoding.readfeatures.Insertion.getSequence()\" is null"))
}
fn clip(v: &SoftClip) -> io::Result<&[u8]> {
    v.getSequence().ok_or_else(|| thrown::null_pointer(ErrorKind::InvalidData, "Cannot read the array length because the return value of \"htsjdk.samtools.cram.encoding.readfeatures.SoftClip.getSequence()\" is null"))
}
fn feature_bases(v: &Bases) -> io::Result<&[u8]> {
    v.getBases().ok_or_else(|| thrown::null_pointer(ErrorKind::InvalidData, "Cannot read the array length because the return value of \"htsjdk.samtools.cram.encoding.readfeatures.Bases.getBases()\" is null"))
}
fn inserted(feature: &Feature) -> io::Result<impl Iterator<Item = u8> + '_> {
    let (single, seq): (_, &[u8]) = match feature {
        Feature::Insertion(v) => (None, insertion(v)?),
        Feature::SoftClip(v) => (None, clip(v)?),
        Feature::InsertBase(v) => (Some(v.getBase() as u8), &[]),
        _ => unreachable!("Only insertion and clipping operators supply inserted bases"),
    };
    Ok(single.into_iter().chain(seq.iter().copied()))
}
fn filled(n: i32, byte: u8) -> io::Result<Vec<u8>> {
    let len = usize::try_from(n).map_err(|_| negative(n))?;
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(io::Error::other)?;
    v.resize(len, byte);
    Ok(v)
}
fn negative(length: i32) -> io::Error {
    thrown::negative_size(ErrorKind::InvalidData, length.to_string())
}
pub(super) fn bounds(i: i32, n: usize) -> io::Error {
    thrown::array_index(
        ErrorKind::InvalidData,
        format!("Index {i} out of bounds for length {n}"),
    )
}
fn at(bytes: &[u8], i: i32) -> io::Result<u8> {
    bytes
        .get(i as usize)
        .copied()
        .ok_or_else(|| bounds(i, bytes.len()))
}
fn put(bytes: &mut [u8], i: i32, base: u8) -> io::Result<()> {
    let n = bytes.len();
    *bytes.get_mut(i as usize).ok_or_else(|| bounds(i, n))? = base;
    Ok(())
}
fn reference_at(bytes: Option<&[u8]>, index: i32) -> io::Result<u8> {
    match bytes {
        Some(v) if index < (v.len() as i32) => at(v, index),
        _ => Ok(b'N'),
    }
}
pub(super) fn arraycopy(
    src: &[u8],
    start: i32,
    dest: &mut [u8],
    pos: i32,
    n: i32,
) -> io::Result<()> {
    if start < 0 {
        return Err(thrown::array_index(
            ErrorKind::InvalidData,
            format!(
                "arraycopy: source index {start} out of bounds for byte[{}]",
                src.len()
            ),
        ));
    }
    if pos < 0 {
        return Err(thrown::array_index(
            ErrorKind::InvalidData,
            format!(
                "arraycopy: destination index {pos} out of bounds for byte[{}]",
                dest.len()
            ),
        ));
    }
    if n < 0 {
        return Err(thrown::array_index(
            ErrorKind::InvalidData,
            format!("arraycopy: length {n} is negative"),
        ));
    }
    let start = start as usize;
    let pos = pos as usize;
    let n = n as usize;
    if start + n > src.len() {
        return Err(thrown::array_index(
            ErrorKind::InvalidData,
            format!(
                "arraycopy: last source index {} out of bounds for byte[{}]",
                start + n,
                src.len()
            ),
        ));
    }
    if pos + n > dest.len() {
        return Err(thrown::array_index(
            ErrorKind::InvalidData,
            format!(
                "arraycopy: last destination index {} out of bounds for byte[{}]",
                pos + n,
                dest.len()
            ),
        ));
    }
    dest[pos..pos + n].copy_from_slice(&src[start..start + n]);
    Ok(())
}

// HTSJDK SequenceUtil uses a 127-entry table, including '=' plus its
// lower-case offset (']'). The legacy decoder indexes it with a signed byte.
const BAM_TABLE: [u8; 127] = {
    let mut table = [b'N'; 127];
    let letters = b"=ABCDGHKMNRSTVWY";
    let mut i = 0;
    while i < letters.len() {
        let c = letters[i];
        table[c as usize] = c;
        table[c as usize + 32] = c;
        i += 1;
    }
    table
};
fn bam(raw: u8) -> io::Result<u8> {
    at(&BAM_TABLE, i32::from(raw & 0x7f))
}
pub(super) fn normalize(mut bases: Vec<u8>) -> io::Result<Vec<u8>> {
    for b in &mut bases {
        *b = at(&BAM_TABLE, i32::from(*b as i8))?;
    }
    Ok(bases)
}
// Equivalence: EQH-CRAM-MATCHES
/// A complete aligned run of identical bytes. Leave truncated or
/// overflowing coordinates to the per-base comparisons.
pub(super) fn exact_run(read: &[u8], pos: i32, reference: &[u8], start: i32, n: i32) -> bool {
    if n <= 0 || start < 0 || pos < 0 || n > i32::MAX - pos || reference.len() > i32::MAX as usize {
        return false;
    }
    let n = n as usize;
    let Some(bases) = read.get(pos as usize..).and_then(|b| b.get(..n)) else {
        return false;
    };
    reference.get(start as usize..).and_then(|r| r.get(..n)) == Some(bases)
}

pub(super) fn bases_equal(a: u8, b: u8) -> bool {
    fn symbol(c: u8) -> u8 {
        let upper = c.to_ascii_uppercase();
        match upper {
            b'.' => b'N',
            _ if b"ABCDGHKMNRSTVWY".contains(&upper) => upper,
            _ => 0,
        }
    }
    a < 127 && b < 127 && (a == b || symbol(a) == symbol(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{
        cram::r#ref::CRAMReferenceSource, SAMSequenceDictionary, SAMSequenceRecord,
    };
    use crate::testing::{rounds, Random};

    struct NoSource;
    impl CRAMReferenceSource for NoSource {
        fn getReferenceBases(
            &mut self,
            _: &SAMSequenceRecord,
            _: bool,
        ) -> Result<Option<Vec<u8>>, String> {
            Ok(None)
        }
        fn getReferenceBasesByRegion(
            &mut self,
            _: &SAMSequenceRecord,
            _: i32,
            _: i32,
        ) -> Result<Option<Vec<u8>>, String> {
            Ok(None)
        }
    }

    /// One of the twelve kinds of features
    fn feature(random: &mut Random, kind: usize, position: i32) -> Feature {
        let bases = random.many(4, |r| r.pick(b"ACGTNacgtR"));
        let base = random.pick(b"ACGTNacgtR") as i8;
        let length = random.below(5) as i32;
        match kind {
            0 => BaseQualityScore::new(position, 30).into(),
            1 => Scores::new(position, bases).into(),
            2 => Bases::new(position, bases).into(),
            3 => Deletion::new(position, length).into(),
            4 => HardClip::new(position, length).into(),
            5 => InsertBase::new(position, base).into(),
            6 => Insertion::new(position, bases).into(),
            7 => Padding::new(position, length).into(),
            8 => ReadBase::new(position, base, 30).into(),
            9 => RefSkip::new(position, length).into(),
            10 => SoftClip::new(position, bases).into(),
            _ => Substitution::new(position, random.below(4) as i8).into(),
        }
    }

    /// Lower-case reference bases are not `plain`, so they are compared one by one.
    #[test]
    fn copied_stretches_restore_the_same_bases_and_tags() {
        let mut random = Random::new(1);
        let mut contigs = SAMSequenceDictionary::new();
        contigs
            .addSequence(SAMSequenceRecord::new("c", 40).unwrap())
            .unwrap();
        let matrix = SubstitutionMatrix::new(vec![0x1b; 5]).unwrap();
        let (mut whole, mut failed, mut restored) = (0, 0, [0; 12]);
        for _ in 0..rounds(20_000) {
            let bases: Vec<u8> = (0..40).map(|_| random.pick(b"ACGTN")).collect();
            let length = 1 + random.below(50) as i32;
            let (mut features, mut kinds) = (Vec::new(), Vec::new());
            let mut position = 0;
            for _ in 0..random.below(5) {
                position += random.below(12) as i32 - i32::from(random.one_in(20));
                kinds.push(random.below(12));
                features.push(feature(&mut random, kinds[kinds.len() - 1], position));
            }
            let start = random.below(45) as i32;
            let tags = !random.one_in(4);
            let restore = |bases: Vec<u8>| {
                let mut source = NoSource;
                let mut region = CRAMReferenceRegion::new(&mut source, &contigs);
                region.setEmbeddedReferenceBases(bases, 0, 1).unwrap();
                let list = Some(features.as_slice());
                CRAMRecordReadFeatures::restoreBasesAndTags(
                    list, false, start, length, &region, &matrix, tags,
                )
                .map(|result| {
                    let md = result.mdString.map(|md| md.to_ascii_uppercase());
                    let cigar = result.cigar.toString();
                    (result.readBases, cigar, md, result.nmCount)
                })
                // The class of the exception with its message.
                .map_err(|error| crate::throwable::throwable(&error).unwrap().toString())
            };
            let one_by_one = restore(bases.to_ascii_lowercase());
            if one_by_one.is_ok() {
                whole += usize::from(features.is_empty());
                kinds.iter().for_each(|&kind| restored[kind] += 1);
            } else {
                failed += 1;
            }
            assert_eq!(restore(bases), one_by_one, "{features:?} {start} {length}");
        }
        assert!(whole > 1_000 && failed > 100, "{whole} {failed}");
        assert!(restored.iter().all(|&n| n > 500), "{restored:?}");
    }
}
