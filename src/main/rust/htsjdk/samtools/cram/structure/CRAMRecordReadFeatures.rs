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
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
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
use super::SubstitutionMatrix;
use crate::htsjdk::samtools::{
    cram::{
        build::{CRAMReferenceRegion, Utils},
        encoding::readfeatures::*,
    },
    Cigar, CigarElement, CigarOperator as Op, SAMRecord,
};
use std::fmt::Write;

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
    pub fn fromOptionalReadFeatures(features: Option<Vec<Feature>>) -> Result<Self, String> {
        Ok(Self::fromReadFeatures(
            features.ok_or("object cannot be null.")?,
        ))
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
    ) -> Result<Self, String> {
        let cigar = record.getCigar().map_err(|e| e.to_string())?;
        let missing;
        let bases = if bam_bases.is_empty() {
            missing = filled(cigar.getReadLength(), b'N')?;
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
                    record.getAlignmentStart(),
                    features,
                    pos,
                    offset,
                    n,
                    bases,
                    record.getBaseQualities(),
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
    ) -> Result<(), String> {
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
    ) -> Result<(), String> {
        let start = alignment_start
            .wrapping_add(alignment_offset)
            .wrapping_sub(1);
        for i in 0..count {
            let index = from_pos.wrapping_add(i);
            let pos = index.wrapping_add(1);
            let raw = reference_at(Some(reference), start.wrapping_add(i))?;
            let base = at(bases, index)?;
            if base == raw {
                continue;
            }
            if b"ACGTN".contains(&base) && b"ACGTN".contains(&raw) {
                features.push(Substitution::fromBases(pos, base as i8, raw as i8).into());
            } else {
                let q = qualities.ok_or(
                    "Cannot invoke \"Object.equals(Object)\" because \"baseQualities\" is null",
                )?;
                let score = if missing_qualities {
                    -1
                } else {
                    at(q, index)? as i8
                };
                features.push(ReadBase::new(pos, base as i8, score).into());
            }
        }
        Ok(())
    }
    pub fn getAlignmentEnd(&self, start: i32, length: i32) -> Result<i32, String> {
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
    pub fn getCigarForReadFeatures(&self, length: i32) -> Result<Cigar, String> {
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
    ) -> Result<Vec<u8>, String> {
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
            let r = reference
                .ok_or("Cannot read the array length because \"referenceBases\" is null")?;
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
    ) -> Result<DecodeResult, String> {
        if length == 0 {
            return Ok(DecodeResult {
                readBases: Vec::new(),
                cigar: match_cigar(0)?,
                mdString: None,
                nmCount: -1,
            });
        }
        let mut bases = if unknown {
            Vec::new()
        } else {
            filled(length, 0)?
        };
        let mut md = MdState::new(compute_md_nm && !unknown);
        let reference = if unknown {
            None
        } else {
            region.getCurrentReferenceBases()
        };
        let mut rp = start.wrapping_sub(1).wrapping_sub(region.getRegionStart());
        let list = features.unwrap_or_default();
        if list.is_empty() {
            if !unknown {
                let r = reference.ok_or(NULL_REFERENCE)?;
                let n = length.min((r.len() as i32).wrapping_sub(rp).max(0));
                // A full reference run with no features can be copied as-is
                // only if BAM conversion leaves every byte unchanged. In
                // that case both symbols passed to MdState.compare are the
                // same valid table index. Keep the checked path for short
                // references, invalid offsets and all noncanonical bytes.
                if n == length && rp >= 0 {
                    if let Some(run) = r.get(rp as usize..).and_then(|s| s.get(..length as usize)) {
                        if run.iter().all(|&b| BAM_TABLE.get(b as usize) == Some(&b)) {
                            bases.copy_from_slice(run);
                            if md.active {
                                md.run = length;
                            }
                            return Ok(md.finish(bases, match_cigar(length)?));
                        }
                    }
                }
                if n < length {
                    bases.fill(b'N');
                }
                if n > 0 {
                    arraycopy(r, rp, &mut bases, 0, n)?;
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

        let mut cigar = CigarState::new();
        let mut pos = 0i32;
        for feature in list {
            let feature_pos = feature.getPosition();
            if !unknown {
                while pos.wrapping_add(1) < feature_pos {
                    let r = reference.ok_or(NULL_REFERENCE)?;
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
                if md.active && rp >= reference.ok_or(NULL_REFERENCE)?.len() as i32 {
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
            while pos < length {
                let r = reference.ok_or(NULL_REFERENCE)?;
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
    fn push(&mut self) -> Result<(), String> {
        self.cigar.add(CigarElement::new(self.len, self.op)?);
        Ok(())
    }
    fn gap(&mut self, position: i32) -> Result<(), String> {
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
    fn add(&mut self, feature: &Feature) -> Result<(), String> {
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
    fn finish(mut self, length: i32, fused: bool) -> Result<Cigar, String> {
        if self.op != Op::M {
            if self.len > 0 || !fused {
                self.push()?;
            }
            let end = self.pos.wrapping_add(self.len);
            if length >= end {
                self.cigar.add(CigarElement::new(
                    length.wrapping_sub(end).wrapping_add(1),
                    Op::M,
                )?);
            }
        } else if length == 0 || length > self.pos.wrapping_sub(1) {
            let n = if length == 0 {
                self.len
            } else {
                length.wrapping_sub(self.pos).wrapping_add(1)
            };
            self.cigar.add(CigarElement::new(n, Op::M)?);
        }
        if self.cigar.isEmpty() {
            match_cigar(length)
        } else {
            Ok(self.cigar)
        }
    }
}
fn match_cigar(length: i32) -> Result<Cigar, String> {
    Ok(Cigar::fromCigarElements(vec![CigarElement::new(
        length,
        Op::M,
    )?]))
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
const NULL_REFERENCE: &str = "Cannot read the array length because \"refBases\" is null";
fn insertion(v: &Insertion) -> Result<&[u8], String> {
    v.getSequence().ok_or_else(||"Cannot read the array length because the return value of \"htsjdk.samtools.cram.encoding.readfeatures.Insertion.getSequence()\" is null".into())
}
fn clip(v: &SoftClip) -> Result<&[u8], String> {
    v.getSequence().ok_or_else(||"Cannot read the array length because the return value of \"htsjdk.samtools.cram.encoding.readfeatures.SoftClip.getSequence()\" is null".into())
}
fn feature_bases(v: &Bases) -> Result<&[u8], String> {
    v.getBases().ok_or_else(||"Cannot read the array length because the return value of \"htsjdk.samtools.cram.encoding.readfeatures.Bases.getBases()\" is null".into())
}
fn inserted(feature: &Feature) -> Result<impl Iterator<Item = u8> + '_, String> {
    let (single, seq): (_, &[u8]) = match feature {
        Feature::Insertion(v) => (None, insertion(v)?),
        Feature::SoftClip(v) => (None, clip(v)?),
        Feature::InsertBase(v) => (Some(v.getBase() as u8), &[]),
        _ => unreachable!("Only insertion and clipping operators supply inserted bases"),
    };
    Ok(single.into_iter().chain(seq.iter().copied()))
}
fn filled(n: i32, byte: u8) -> Result<Vec<u8>, String> {
    let len = usize::try_from(n).map_err(|_| n.to_string())?;
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|e| e.to_string())?;
    v.resize(len, byte);
    Ok(v)
}
fn bounds(i: i32, n: usize) -> String {
    format!("Index {i} out of bounds for length {n}")
}
fn at(bytes: &[u8], i: i32) -> Result<u8, String> {
    bytes
        .get(i as usize)
        .copied()
        .ok_or_else(|| bounds(i, bytes.len()))
}
fn put(bytes: &mut [u8], i: i32, base: u8) -> Result<(), String> {
    let n = bytes.len();
    *bytes.get_mut(i as usize).ok_or_else(|| bounds(i, n))? = base;
    Ok(())
}
fn reference_at(bytes: Option<&[u8]>, index: i32) -> Result<u8, String> {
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
) -> Result<(), String> {
    if start < 0 {
        return Err(format!(
            "arraycopy: source index {start} out of bounds for byte[{}]",
            src.len()
        ));
    }
    if pos < 0 {
        return Err(format!(
            "arraycopy: destination index {pos} out of bounds for byte[{}]",
            dest.len()
        ));
    }
    if n < 0 {
        return Err(format!("arraycopy: length {n} is negative"));
    }
    let start = start as usize;
    let pos = pos as usize;
    let n = n as usize;
    if start + n > src.len() {
        return Err(format!(
            "arraycopy: last source index {} out of bounds for byte[{}]",
            start + n,
            src.len()
        ));
    }
    if pos + n > dest.len() {
        return Err(format!(
            "arraycopy: last destination index {} out of bounds for byte[{}]",
            pos + n,
            dest.len()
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
fn bam(raw: u8) -> Result<u8, String> {
    at(&BAM_TABLE, i32::from(raw & 0x7f))
}
pub(super) fn normalize(mut bases: Vec<u8>) -> Result<Vec<u8>, String> {
    for b in &mut bases {
        *b = at(&BAM_TABLE, i32::from(*b as i8))?;
    }
    Ok(bases)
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
