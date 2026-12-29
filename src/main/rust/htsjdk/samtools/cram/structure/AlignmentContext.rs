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

//! CRAM reference and coordinates. Construction accepts older out-of-spec
//! coordinate values. Strict validation is an explicit separate operation.
#![allow(non_snake_case)]
use super::super::{
    r#ref::{ReferenceContext, ReferenceContextType},
    CRAMException,
};
use crate::htsjdk::samtools::util::Log;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AlignmentContext {
    reference: ReferenceContext,
    start: i32,
    span: i32,
}
impl AlignmentContext {
    // The CRAM EOF container uses the three ASCII bytes "EOF" as its alignment start.
    pub(crate) const EOF_ALIGNMENT_START: i32 = 0x454F46;
    pub(crate) const EOF_ALIGNMENT_SPAN: i32 = 0;
    pub const NO_ALIGNMENT_START: i32 = 0;
    pub const NO_ALIGNMENT_SPAN: i32 = 0;
    pub const NO_ALIGNMENT_END: i32 = 0;
    pub const MULTIPLE_REFERENCE_CONTEXT: Self =
        Self::new(ReferenceContext::MULTIPLE_REFERENCE_CONTEXT, 0, 0);
    pub const UNMAPPED_UNPLACED_CONTEXT: Self =
        Self::new(ReferenceContext::UNMAPPED_UNPLACED_CONTEXT, 0, 0);
    pub const EOF_CONTAINER_CONTEXT: Self = Self::new(
        ReferenceContext::UNMAPPED_UNPLACED_CONTEXT,
        Self::EOF_ALIGNMENT_START,
        Self::EOF_ALIGNMENT_SPAN,
    );
    pub const fn new(reference: ReferenceContext, start: i32, span: i32) -> Self {
        Self {
            reference,
            start,
            span,
        }
    }
    pub const fn getReferenceContext(&self) -> ReferenceContext {
        self.reference
    }
    pub const fn getAlignmentStart(&self) -> i32 {
        self.start
    }
    pub const fn getAlignmentSpan(&self) -> i32 {
        self.span
    }

    pub fn validateAlignmentContext(
        strict: bool,
        reference: ReferenceContext,
        start: i32,
        span: i32,
    ) -> Result<(), CRAMException> {
        Self::validateWithWarning(strict, reference, start, span, |message| {
            Log::getInstance("AlignmentContext").warn([message])
        })
    }

    /// Supply the native equivalent of the Java warning logger.
    pub fn validateWithWarning(
        strict: bool,
        reference: ReferenceContext,
        start: i32,
        span: i32,
        warn: impl FnOnce(&str),
    ) -> Result<(), CRAMException> {
        let message = match reference.getType() {
            ReferenceContextType::SINGLE_REFERENCE_TYPE if start < 0 => format!(
                "Single-reference alignment context with an invalid start detected (index {}/start {start}/span {span})",
                reference.getReferenceContextID()
            ),
            ReferenceContextType::UNMAPPED_UNPLACED_TYPE
                if (start, span) != (0, 0)
                    && (start, span) != (Self::EOF_ALIGNMENT_START, Self::EOF_ALIGNMENT_SPAN) =>
            {
                format!("Unmapped/unplaced alignment context with invalid start/span detected ({start}/{span})")
            }
            ReferenceContextType::MULTIPLE_REFERENCE_TYPE if (start, span) != (0, 0) => {
                format!("Multi-reference alignment context with invalid start/span detected ({start}/{span})")
            }
            _ => return Ok(()),
        };
        if strict {
            Err(CRAMException::withMessage(message))
        } else {
            warn(&message);
            Ok(())
        }
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        [self.reference.hashCode(), self.start, self.span]
            .into_iter()
            .fold(1i32, |n, v| n.wrapping_mul(31).wrapping_add(v))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for AlignmentContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "sequenceId={}, start={}, span={}",
            self.reference, self.start, self.span
        )
    }
}
