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

//! VCF contig declarations and their SAM sequence records.
#![allow(non_snake_case)]
use super::{
    vcf_simple_header_line::simple_header, VCFConstants, VCFHeaderFields,
    VCFHeaderLineError as Error, VCFHeaderVersion, VCFSimpleHeaderLine,
};
use crate::htsjdk::{
    samtools::{util::FormatUtil, SAMSequenceRecord},
    tribble::TribbleException,
};
use std::{any::Any, fmt};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFContigHeaderLine(VCFSimpleHeaderLine, i32);
simple_header!(VCFContigHeaderLine);
impl VCFContigHeaderLine {
    pub fn new(
        line: &str,
        version: VCFHeaderVersion,
        key: &str,
        contigIndex: i32,
    ) -> Result<Self, Error> {
        Self::checked(
            VCFSimpleHeaderLine::parse(line, version, key, None)?,
            contigIndex,
        )
    }
    pub fn fromFields(mapping: VCFHeaderFields, contigIndex: i32) -> Result<Self, Error> {
        Self::checked(
            VCFSimpleHeaderLine::fromFields(VCFConstants::CONTIG_HEADER_KEY, mapping)?,
            contigIndex,
        )
    }
    fn checked(base: VCFSimpleHeaderLine, index: i32) -> Result<Self, Error> {
        if index < 0 {
            return Err(TribbleException::new("The contig index is less than zero.").into());
        }
        Ok(Self(base, index))
    }
    /// The SAM overload copies the supplied sequence index verbatim, even
    /// when the sequence has yet to be assigned an index.
    pub fn fromSequenceRecord(
        record: &SAMSequenceRecord,
        assembly: Option<&str>,
    ) -> Result<Self, Error> {
        let mut fields = VCFHeaderFields::new();
        fields.insertOptional("ID", record.getSequenceName().map(str::to_owned));
        fields.insert("length", record.getSequenceLength().to_string());
        if let Some(a) = assembly {
            fields.insert("assembly", a);
        }
        Ok(Self(
            VCFSimpleHeaderLine::fromFields(VCFConstants::CONTIG_HEADER_KEY, fields)?,
            record.getSequenceIndex(),
        ))
    }
    pub fn getContigIndex(&self) -> i32 {
        self.1
    }
    pub fn getSAMSequenceRecord(&self) -> Result<SAMSequenceRecord, Error> {
        let length = match self.getGenericFieldValue("length") {
            Some(s) => FormatUtil::new().parseInt(s).map_err(Error::NumberFormat)?,
            None => SAMSequenceRecord::UNKNOWN_SEQUENCE_LENGTH,
        };
        let mut record = SAMSequenceRecord::new(self.getID(), length)?;
        record.setAssembly(self.getGenericFieldValue("assembly"));
        record.setSequenceIndex(self.1);
        Ok(record)
    }
    pub fn hashCode(&self) -> i32 {
        self.0.hashCode().wrapping_mul(31).wrapping_add(self.1)
    }
    /// Only comparisons between two contig lines use dictionary order.
    pub fn compareTo<T: fmt::Display + Any>(&self, other: &T) -> i32 {
        match (other as &dyn Any).downcast_ref::<Self>() {
            Some(other) => self.1.cmp(&other.1) as i32,
            None => self.0.compareTo(other),
        }
    }
}
