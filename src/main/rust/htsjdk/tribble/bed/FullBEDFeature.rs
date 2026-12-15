/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! BED features with exon blocks. The two Java inner classes differ in
//! coordinate bounds, coding length and amino acid numbering.
#![allow(non_snake_case)]

use super::{BEDFeature, SimpleBEDFeature};
use crate::htsjdk::{
    samtools::util::Locatable,
    tribble::{annotation::Strand, util::Color, Feature, NamedFeature},
};
use std::{
    ops::{Deref, DerefMut},
    sync::{Arc, Mutex},
};

#[derive(Debug)]
pub struct FullBEDFeature {
    feature: SimpleBEDFeature,
    exons: Option<Vec<Option<Exon>>>,
}

impl FullBEDFeature {
    pub fn new<'a>(chr: impl Into<Option<&'a str>>, start: i32, end: i32) -> Self {
        Self {
            feature: SimpleBEDFeature::new(start, end, chr),
            exons: Some(Vec::new()),
        }
    }

    pub fn setExons(&mut self, exons: impl Into<Option<Vec<Option<Exon>>>>) {
        self.exons = exons.into();
    }

    pub fn getExonsMut(&mut self) -> Option<&mut Vec<Option<Exon>>> {
        self.exons.as_mut()
    }

    /// The object overload resets the entire list before appending a null exon.
    pub fn addExon(&mut self, exon: impl Into<Option<Exon>>) -> Result<(), &'static str> {
        let exon = exon.into();
        if exon.is_none() {
            self.exons = Some(Vec::new());
        }
        self.exons
            .as_mut()
            .ok_or("Cannot invoke \"java.util.List.add(Object)\" because \"this.exons\" is null")?
            .push(exon);
        Ok(())
    }

    pub fn addExonWithCoordinates(
        &mut self,
        start: i32,
        end: i32,
        coding_start: i32,
        coding_end: i32,
        number: i32,
    ) -> Result<(), &'static str> {
        let mut exon = Exon::new(self, start, end);
        exon.setCodingStart(coding_start);
        exon.setCodingEnd(coding_end);
        exon.setNumber(number);
        self.addExon(exon)
    }
}

impl Deref for FullBEDFeature {
    type Target = SimpleBEDFeature;
    fn deref(&self) -> &Self::Target {
        &self.feature
    }
}
impl DerefMut for FullBEDFeature {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.feature
    }
}

impl Locatable for FullBEDFeature {
    fn getContig(&self) -> Option<&str> {
        self.feature.getContig()
    }
    fn getStart(&self) -> i32 {
        self.feature.getStart()
    }
    fn getEnd(&self) -> i32 {
        self.feature.getEnd()
    }
}
impl Feature for FullBEDFeature {}
impl NamedFeature for FullBEDFeature {
    fn getName(&self) -> Option<&str> {
        self.feature.getName()
    }
}
impl BEDFeature for FullBEDFeature {
    fn getStrand(&self) -> Strand {
        self.feature.getStrand()
    }
    fn getType(&self) -> Option<&str> {
        self.feature.getType()
    }
    fn getColor(&self) -> Option<Color> {
        self.feature.getColor()
    }
    fn getDescription(&self) -> Option<&str> {
        self.feature.getDescription()
    }
    fn getExons(&self) -> Option<&[Option<Exon>]> {
        self.exons.as_deref()
    }
    fn getScore(&self) -> f32 {
        self.feature.getScore()
    }
    fn getLink(&self) -> Option<&str> {
        self.feature.getLink()
    }
}

pub type Exon = BEDExon<false>;
pub type Exon2 = BEDExon<true>;

/// Shared storage for the two nested exon classes. Exon2 calls the enclosing
/// feature's getStart/getEnd, even if its constructor received narrower bounds.
#[derive(Clone, Debug)]
pub struct BEDExon<const USE_PARENT_BOUNDS: bool> {
    parent: Arc<Mutex<super::simple_bed_feature::BedLocus>>,
    start: i32,
    end: i32,
    coding_start: i32,
    coding_end: i32,
    number: i32,
    reading_frame: i32,
    utr: bool,
    mrna_base: i32,
}

impl<const USE_PARENT_BOUNDS: bool> BEDExon<USE_PARENT_BOUNDS> {
    fn with_coding_range(
        feature: &FullBEDFeature,
        start: i32,
        end: i32,
        coding_start: i32,
        coding_end: i32,
    ) -> Self {
        Self {
            parent: Arc::clone(&feature.locus),
            start,
            end,
            coding_start,
            coding_end,
            number: 0,
            reading_frame: -1,
            utr: false,
            mrna_base: -1,
        }
    }
    fn bounds(&self) -> (i32, i32, Strand) {
        let parent = self.parent.lock().unwrap_or_else(|err| err.into_inner());
        if USE_PARENT_BOUNDS {
            (parent.start, parent.end, parent.strand)
        } else {
            (self.start, self.end, parent.strand)
        }
    }
    pub fn setMrnaBase(&mut self, base: i32) {
        self.mrna_base = base;
    }
    pub fn setUTR(&mut self, utr: bool) {
        self.utr = utr;
        let (start, end, strand) = self.bounds();
        self.coding_start = if strand == Strand::POSITIVE {
            end
        } else {
            start
        };
        self.coding_end = self.coding_start;
    }
    pub fn setCodingStart(&mut self, start: i32) {
        self.coding_start = self.bounds().0.max(start);
    }
    pub fn setCodingEnd(&mut self, end: i32) {
        self.coding_end = self.bounds().1.min(end);
    }
    pub fn setReadingFrame(&mut self, offset: i32) {
        self.reading_frame = offset;
    }
    pub fn setPhase(&mut self, phase: i32) {
        match self.bounds().2 {
            Strand::POSITIVE => self.reading_frame = phase,
            Strand::NEGATIVE => self.reading_frame = self.getCodingLength().wrapping_sub(phase) % 3,
            Strand::NONE => {}
        }
    }
    pub fn getCdStart(&self) -> i32 {
        self.coding_start
    }
    pub fn getCdEnd(&self) -> i32 {
        self.coding_end
    }
    pub fn getCodingLength(&self) -> i32 {
        if self.utr {
            return 0;
        }
        self.coding_end
            .wrapping_sub(self.coding_start)
            .wrapping_add(i32::from(!USE_PARENT_BOUNDS))
            .max(0)
    }
    pub fn getReadingShift(&self) -> i32 {
        self.reading_frame
    }
    pub fn getNumber(&self) -> i32 {
        self.number
    }
    pub fn setNumber(&mut self, number: i32) {
        self.number = number;
    }
    fn label(&self) -> String {
        if self.number > 0 {
            format!("Exon number: {}", self.number)
        } else {
            String::new()
        }
    }
}

impl BEDExon<false> {
    pub fn new(feature: &FullBEDFeature, start: i32, end: i32) -> Self {
        Self::with_coding_range(feature, start, end, start, end)
    }
    pub fn getValueString(&self, _position: f64) -> String {
        self.label()
    }
}

impl BEDExon<true> {
    pub fn new(
        feature: &FullBEDFeature,
        start: i32,
        end: i32,
        coding_start: i32,
        coding_end: i32,
    ) -> Self {
        Self::with_coding_range(feature, start, end, coding_start, coding_end)
    }
    pub fn getAminoAcidNumber(&self, coordinate: i32) -> Result<i32, &'static str> {
        if self.mrna_base < 0 {
            return Ok(-1);
        }
        let (start, end, strand) = self.bounds();
        if coordinate < start || coordinate > end {
            return Err("IndexOutOfBoundsException");
        }
        let mrna = match strand {
            Strand::POSITIVE => self
                .mrna_base
                .wrapping_add(coordinate.wrapping_sub(self.coding_start))
                .wrapping_sub(1),
            Strand::NEGATIVE => self
                .mrna_base
                .wrapping_add(self.coding_end.wrapping_sub(coordinate)),
            Strand::NONE => return Ok(0),
        };
        Ok(if mrna < 0 { -1 } else { mrna / 3 + 1 })
    }
    pub fn getValueString(&self, position: f64) -> Result<String, &'static str> {
        let mut text = self.label();
        let number = self.getAminoAcidNumber(position as i32)?;
        if number > 0 {
            text.push_str(&format!("<br>Amino acid number: {number}"));
        }
        Ok(text)
    }
}
