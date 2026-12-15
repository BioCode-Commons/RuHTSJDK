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

//! An @PG header line. Equivalence ignores ID while equality includes it.
#![allow(non_snake_case)]

use super::{
    abstract_sam_header_record::{attribute, header_record, Attributes},
    util::TupleElement,
    AbstractSAMHeaderRecord,
};
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SAMProgramRecord {
    id: Option<String>,
    attributes: Attributes,
}
header_record!(SAMProgramRecord, getProgramGroupId);

impl SAMProgramRecord {
    pub const PROGRAM_GROUP_ID_TAG: &'static str = "ID";
    pub const PROGRAM_NAME_TAG: &'static str = "PN";
    pub const PROGRAM_VERSION_TAG: &'static str = "VN";
    pub const COMMAND_LINE_TAG: &'static str = "CL";
    pub const PREVIOUS_PROGRAM_GROUP_ID_TAG: &'static str = "PP";
    pub const STANDARD_TAGS: &'static [&'static str] = &["ID", "PN", "VN", "CL", "PP"];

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
        self.getProgramGroupId()
    }
    pub fn getProgramGroupId(&self) -> Option<&str> {
        self.id.as_deref()
    }
    attribute!(getProgramName, setProgramName, PROGRAM_NAME_TAG);
    attribute!(getProgramVersion, setProgramVersion, PROGRAM_VERSION_TAG);
    attribute!(getCommandLine, setCommandLine, COMMAND_LINE_TAG);
    attribute!(
        getPreviousProgramGroupId,
        setPreviousProgramGroupId,
        PREVIOUS_PROGRAM_GROUP_ID_TAG
    );

    pub fn equivalent(&self, other: &Self) -> bool {
        self.attributes == other.attributes
    }
    pub fn hashCode(&self) -> i32 {
        self.id
            .javaHashCode()
            .wrapping_mul(31)
            .wrapping_add(self.attributesHashCode())
    }
    pub fn getSAMString(&self) -> String {
        self.attributes
            .line(format!("@PG\tID:{}", self.getId().unwrap_or("null")))
    }
}
impl fmt::Display for SAMProgramRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SAMProgramRecord{}", self.attributes)
    }
}
