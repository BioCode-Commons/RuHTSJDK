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

//! BED annotations without exon blocks.
#![allow(non_snake_case)]

use super::{BEDFeature, Exon};
use crate::htsjdk::{
    samtools::util::Locatable,
    tribble::{annotation::Strand, util::Color, Feature, NamedFeature},
};
use std::sync::{Arc, Mutex, MutexGuard};

/// An exon retains access to its enclosing feature's current coordinates
/// and strand even after a caller moves the exon to another list.
#[derive(Debug)]
pub(super) struct BedLocus {
    pub start: i32,
    pub end: i32,
    pub strand: Strand,
}

#[derive(Debug)]
pub struct SimpleBEDFeature {
    chr: Option<String>,
    pub(super) locus: Arc<Mutex<BedLocus>>,
    name: Option<String>,
    score: f32,
    feature_type: Option<String>,
    color: Option<Color>,
    description: Option<String>,
    link: Option<String>,
}

impl SimpleBEDFeature {
    pub fn new<'a>(start: i32, end: i32, chr: impl Into<Option<&'a str>>) -> Self {
        Self {
            chr: chr.into().map(str::to_owned),
            locus: Arc::new(Mutex::new(BedLocus {
                start,
                end,
                strand: Strand::NONE,
            })),
            name: Some(String::new()),
            score: f32::NAN,
            feature_type: Some(String::new()),
            color: None,
            description: None,
            link: None,
        }
    }

    fn locus(&self) -> MutexGuard<'_, BedLocus> {
        self.locus.lock().unwrap_or_else(|err| err.into_inner())
    }
    pub fn setChr<'a>(&mut self, chr: impl Into<Option<&'a str>>) {
        self.chr = chr.into().map(str::to_owned);
    }
    pub fn setStart(&mut self, start: i32) {
        self.locus().start = start;
    }
    pub fn setEnd(&mut self, end: i32) {
        self.locus().end = end;
    }
    pub fn setStrand(&mut self, strand: Strand) {
        self.locus().strand = strand;
    }
    pub fn setName<'a>(&mut self, name: impl Into<Option<&'a str>>) {
        self.name = name.into().map(str::to_owned);
    }
    pub fn setType<'a>(&mut self, value: impl Into<Option<&'a str>>) {
        self.feature_type = value.into().map(str::to_owned);
    }
    pub fn setDescription<'a>(&mut self, description: impl Into<Option<&'a str>>) {
        self.description = description.into().map(str::to_owned);
    }
    pub fn setLink<'a>(&mut self, link: impl Into<Option<&'a str>>) {
        self.link = link.into().map(str::to_owned);
    }
    pub fn setColor(&mut self, color: impl Into<Option<Color>>) {
        self.color = color.into();
    }
    pub fn setScore(&mut self, score: f32) {
        self.score = score;
    }
}

impl Locatable for SimpleBEDFeature {
    fn getContig(&self) -> Option<&str> {
        self.chr.as_deref()
    }
    fn getStart(&self) -> i32 {
        self.locus().start
    }
    fn getEnd(&self) -> i32 {
        self.locus().end
    }
}

impl Feature for SimpleBEDFeature {}

impl NamedFeature for SimpleBEDFeature {
    fn getName(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

impl BEDFeature for SimpleBEDFeature {
    fn getStrand(&self) -> Strand {
        self.locus().strand
    }
    fn getType(&self) -> Option<&str> {
        self.feature_type.as_deref()
    }
    fn getColor(&self) -> Option<Color> {
        self.color
    }
    fn getDescription(&self) -> Option<&str> {
        self.description.as_deref()
    }
    fn getExons(&self) -> Option<&[Option<Exon>]> {
        Some(&[])
    }
    fn getScore(&self) -> f32 {
        self.score
    }
    fn getLink(&self) -> Option<&str> {
        self.link.as_deref()
    }
}
