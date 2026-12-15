/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! SAM @RG lines, including typed date, barcode and insert-size access.
#![allow(non_snake_case)]

use super::{
    abstract_sam_header_record::{attribute, header_record, Attributes},
    util::{FormatUtil, InvalidDateException, Iso8601Date, SamConstants, TupleElement},
};
use std::fmt;

macro_rules! platforms {
    ($($platform:ident),+ $(,)?) => {
        #[derive(Clone,Copy,Debug,Eq,PartialEq,Hash,Ord,PartialOrd)]
        pub enum PlatformValue { $($platform),+ }
        impl PlatformValue {
            pub const fn values() -> &'static [Self] { &[$(Self::$platform),+] }
            pub const fn name(self) -> &'static str {
                match self { $(Self::$platform => stringify!($platform)),+ }
            }
            pub const fn ordinal(self) -> i32 { self as i32 }
            pub fn valueOf(name:&str) -> Result<Self,String> {
                match name {
                    $(stringify!($platform)=>Ok(Self::$platform),)+
                    _=>Err(format!("No enum constant htsjdk.samtools.SAMReadGroupRecord.PlatformValue.{name}"))
                }
            }
        }
    };
}
platforms!(
    BGI, CAPILLARY, DNBSEQ, ELEMENT, HELICOS, ILLUMINA, IONTORRENT, LS454, ONT, OTHER, PACBIO,
    SINGULAR, SOLID, ULTIMA
);
impl fmt::Display for PlatformValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SAMReadGroupRecord {
    id: Option<String>,
    attributes: Attributes,
}

header_record!(SAMReadGroupRecord, getReadGroupId);
impl SAMReadGroupRecord {
    pub const READ_GROUP_ID_TAG: &'static str = "ID";
    pub const SEQUENCING_CENTER_TAG: &'static str = "CN";
    pub const DESCRIPTION_TAG: &'static str = "DS";
    pub const DATE_RUN_PRODUCED_TAG: &'static str = "DT";
    pub const FLOW_ORDER_TAG: &'static str = "FO";
    pub const KEY_SEQUENCE_TAG: &'static str = "KS";
    pub const LIBRARY_TAG: &'static str = "LB";
    pub const PROGRAM_GROUP_TAG: &'static str = "PG";
    pub const PREDICTED_MEDIAN_INSERT_SIZE_TAG: &'static str = "PI";
    pub const PLATFORM_TAG: &'static str = "PL";
    pub const PLATFORM_MODEL_TAG: &'static str = "PM";
    pub const PLATFORM_UNIT_TAG: &'static str = "PU";
    pub const READ_GROUP_SAMPLE_TAG: &'static str = "SM";
    pub const BARCODE_TAG: &'static str = "BC";
    pub const STANDARD_TAGS: &'static [&'static str] = &[
        "ID", "CN", "DS", "DT", "FO", "KS", "LB", "PG", "PI", "PL", "PM", "PU", "SM", "BC",
    ];

    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: Some(id.into()),
            attributes: Attributes::default(),
        }
    }
    pub fn fromOptionalId(id: Option<&str>) -> Self {
        Self {
            id: id.map(str::to_owned),
            attributes: Attributes::default(),
        }
    }
    pub fn copyWithId(id: impl Into<String>, source: &Self) -> Self {
        Self {
            id: Some(id.into()),
            attributes: source.attributes.clone(),
        }
    }
    pub fn getId(&self) -> Option<&str> {
        self.getReadGroupId()
    }
    pub fn getReadGroupId(&self) -> Option<&str> {
        self.id.as_deref()
    }

    attribute!(getSample, setSample, READ_GROUP_SAMPLE_TAG);
    attribute!(getLibrary, setLibrary, LIBRARY_TAG);
    attribute!(getPlatformUnit, setPlatformUnit, PLATFORM_UNIT_TAG);
    attribute!(getPlatform, setPlatform, PLATFORM_TAG);
    attribute!(getFlowOrder, setFlowOrder, FLOW_ORDER_TAG);
    attribute!(getKeySequence, setKeySequence, KEY_SEQUENCE_TAG);
    attribute!(
        getSequencingCenter,
        setSequencingCenter,
        SEQUENCING_CENTER_TAG
    );
    attribute!(getDescription, setDescription, DESCRIPTION_TAG);
    attribute!(getProgramGroup, setProgramGroup, PROGRAM_GROUP_TAG);
    attribute!(getPlatformModel, setPlatformModel, PLATFORM_MODEL_TAG);

    /// The absence of BC and a present empty BC have distinct results.
    pub fn getBarcodes(&self) -> Option<Vec<&str>> {
        let raw = self.getAttribute(Self::BARCODE_TAG)?;
        let trimmed = raw.trim_end_matches(SamConstants::BARCODE_SEQUENCE_DELIMITER);
        Some(if trimmed.is_empty() {
            Vec::new()
        } else {
            trimmed
                .split(SamConstants::BARCODE_SEQUENCE_DELIMITER)
                .collect()
        })
    }
    pub fn setBarcodes(&mut self, values: Option<&[&str]>) -> Result<(), &'static str> {
        if let Some(values) = values {
            if values.iter().any(|s| s.is_empty()) {
                return Err("A barcode must not be an empty String");
            }
            self.setAttribute(
                Self::BARCODE_TAG,
                Some(&values.join(SamConstants::BARCODE_SEQUENCE_DELIMITER)),
            );
        } else {
            self.setAttribute(Self::BARCODE_TAG, None);
        }
        Ok(())
    }

    pub fn getRunDate(&self) -> Result<Option<Iso8601Date>, InvalidDateException> {
        self.getAttribute(Self::DATE_RUN_PRODUCED_TAG)
            .map(Iso8601Date::new)
            .transpose()
    }
    pub fn setRunDate(&mut self, value: Option<Iso8601Date>) {
        self.setAttribute(
            Self::DATE_RUN_PRODUCED_TAG,
            value.map(|date| date.toString()).as_deref(),
        );
    }
    pub fn setRunDateMillis(&mut self, value: Option<i64>) {
        self.setRunDate(value.map(Iso8601Date::fromDate));
    }
    pub fn getPredictedMedianInsertSize(&self) -> Result<Option<i32>, String> {
        self.getAttribute(Self::PREDICTED_MEDIAN_INSERT_SIZE_TAG)
            .map(|s| FormatUtil::new().parseInt(s))
            .transpose()
    }
    pub fn setPredictedMedianInsertSize(&mut self, value: Option<i32>) {
        self.setAttribute(
            Self::PREDICTED_MEDIAN_INSERT_SIZE_TAG,
            value.map(|v| v.to_string()).as_deref(),
        );
    }
    pub fn equivalent(&self, other: &Self) -> bool {
        self.attributes == other.attributes
    }
    /// Unlike @PG, the Java implementation dereferences the ID without a null check.
    pub fn hashCode(&self) -> Result<i32, &'static str> {
        self.getId()
            .map(TupleElement::javaHashCode)
            .ok_or("Cannot invoke \"String.hashCode()\" because \"this.mReadGroupId\" is null")
    }
    pub fn getSAMString(&self) -> String {
        self.attributes
            .line(format!("@RG\tID:{}", self.getId().unwrap_or("null")))
    }
}
impl fmt::Display for SAMReadGroupRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SAMReadGroupRecord{}", self.attributes)
    }
}
