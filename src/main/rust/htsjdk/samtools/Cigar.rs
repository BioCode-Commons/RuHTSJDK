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

//! Ordered CIGAR operations and HTSJDK 5.0.0 validation rules.
#![allow(non_snake_case)]

use super::{
    CigarElement, CigarOperator, SAMValidationError, SAMValidationErrorType, TextCigarCodec,
};
use std::{fmt, slice, sync::Arc};

// Most BAM records contain one CIGAR word. Keep that word in the
// space normally occupied by the vector and allocate only on a second
// append. Empty vectors do not allocate. The public view stays a slice.
#[derive(Clone, PartialEq, Eq)]
enum Elements {
    Single(CigarElement),
    List(Vec<CigarElement>),
}
impl Default for Elements {
    fn default() -> Self {
        Self::List(Vec::new())
    }
}
impl std::ops::Deref for Elements {
    type Target = [CigarElement];
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Single(element) => slice::from_ref(element),
            Self::List(list) => list,
        }
    }
}
impl std::hash::Hash for Elements {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self[..].hash(state);
    }
}
impl fmt::Debug for Elements {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self[..].fmt(f)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Cigar {
    elements: Elements,
}

impl Cigar {
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) fn single(element: CigarElement) -> Self {
        Self {
            elements: Elements::Single(element),
        }
    }

    /// Java `Cigar(List<CigarElement>)`.
    pub fn fromCigarElements(elements: Vec<CigarElement>) -> Self {
        let elements = match elements.as_slice() {
            &[only] => Elements::Single(only),
            _ => Elements::List(elements),
        };
        Self { elements }
    }

    pub fn getCigarElements(&self) -> &[CigarElement] {
        &self.elements
    }

    pub fn getCigarElement(&self, index: i32) -> Result<&CigarElement, String> {
        self.elements.get(index as usize).ok_or_else(|| {
            format!(
                "Index {index} out of bounds for length {}",
                self.elements.len()
            )
        })
    }

    pub fn add(&mut self, element: CigarElement) {
        match &mut self.elements {
            Elements::List(list) if list.is_empty() => self.elements = Elements::Single(element),
            Elements::Single(first) => {
                let mut list = Vec::with_capacity(4);
                list.extend_from_slice(&[*first, element]);
                self.elements = Elements::List(list);
            }
            Elements::List(list) => list.push(element),
        }
    }
    pub fn numCigarElements(&self) -> i32 {
        self.elements.len() as i32
    }
    pub fn isEmpty(&self) -> bool {
        self.elements.is_empty()
    }

    fn length(elements: &[CigarElement], count: impl Fn(CigarOperator) -> bool) -> i32 {
        elements
            .iter()
            .filter(|e| count(e.getOperator()))
            .fold(0_i32, |total, e| total.wrapping_add(e.getLength()))
    }

    #[inline]
    pub fn getReferenceLength(&self) -> i32 {
        if let Elements::Single(e) = &self.elements {
            return if e.getOperator().consumesReferenceBases() {
                e.getLength()
            } else {
                0
            };
        }
        Self::length(&self.elements, CigarOperator::consumesReferenceBases)
    }

    pub fn getPaddedReferenceLength(&self) -> i32 {
        Self::length(&self.elements, |op| {
            op.consumesReferenceBases() || op.isPadding()
        })
    }

    pub fn getReadLength(&self) -> i32 {
        Self::getReadLengthFromElements(&self.elements)
    }

    /// Java `getReadLength(List<CigarElement>)`.
    pub fn getReadLengthFromElements(elements: &[CigarElement]) -> i32 {
        Self::length(elements, CigarOperator::consumesReadBases)
    }

    fn isRealOperator(op: CigarOperator) -> bool {
        op.isAlignment() || op.isIndelOrSkippedRegion()
    }

    /// Return `None` when valid. Multiple errors at one position retain their
    /// original order. Each repeated indel pair produces a separate warning.
    pub fn isValid(
        &self,
        read_name: Option<&str>,
        record_number: i64,
    ) -> Option<Vec<SAMValidationError>> {
        use CigarOperator::{D, H, I, P, S};
        use SAMValidationErrorType::{ADJACENT_INDEL_IN_CIGAR, INVALID_CIGAR as INVALID};
        const SOFT: &str =
            "Soft clipping CIGAR operator can only be inside of hard clipping operator";
        let elements = self.getCigarElements();
        let n = elements.len();
        if n == 0 {
            return None;
        }
        let mut errors = Vec::new();
        let mut shared_name: Option<Arc<str>> = None;
        let mut report = |kind, message: &'static str| {
            let name =
                read_name.map(|s| Arc::clone(shared_name.get_or_insert_with(|| Arc::from(s))));
            errors.push(SAMValidationError::forCigar(
                kind,
                message,
                name,
                record_number,
            ));
        };
        let mut seen_real = false;
        for (i, e) in elements.iter().enumerate() {
            let op = e.getOperator();
            if e.getLength() == 0 {
                report(INVALID, "CIGAR element with zero length");
            }
            match op {
                H if i != 0 && i + 1 != n => report(
                    INVALID,
                    "Hard clipping operator not at start or end of CIGAR",
                ),
                S if i != 0 && i + 1 != n => {
                    // A three-element CIGAR can place S immediately inside either H.
                    let inside_left = i == 1 && elements[0].getOperator() == H;
                    let inside_right = i + 2 == n && elements[n - 1].getOperator() == H;
                    if !inside_left && !inside_right {
                        if i == 1 || i + 2 == n {
                            report(INVALID, SOFT);
                        } else {
                            report(
                                INVALID,
                                "Soft clipping CIGAR operator can at start or end of read, or be inside of hard clipping operator",
                            );
                        }
                    }
                }
                H | S => {}
                P => {
                    // A leading pad is permitted, including at the first alignment position.
                    if i == 0 {
                        continue;
                    }
                    if i + 1 == n {
                        report(INVALID, "Padding operator not valid at end of CIGAR");
                    } else if !Self::isRealOperator(elements[i - 1].getOperator())
                        || !Self::isRealOperator(elements[i + 1].getOperator())
                    {
                        report(
                            INVALID,
                            "Padding operator not between real operators in CIGAR",
                        );
                    }
                }
                I | D => {
                    seen_real = true;
                    for next in &elements[i + 1..] {
                        let next = next.getOperator();
                        if next.isAlignment() || next == CigarOperator::N || next.isPadding() {
                            break;
                        }
                        if op == next {
                            let message = if op == I {
                                "No M or N operator between pair of I operators in CIGAR"
                            } else {
                                "No M or N operator between pair of D operators in CIGAR"
                            };
                            report(ADJACENT_INDEL_IN_CIGAR, message);
                        }
                    }
                }
                _ => seen_real = true,
            }
        }
        if !seen_real {
            report(INVALID, "No real operator (M|I|D|N) in CIGAR");
        }
        (!errors.is_empty()).then_some(errors)
    }

    /// Coalesce consecutive identical operators into runs.
    pub fn fromCigarOperators(operators: &[CigarOperator]) -> Result<Self, String> {
        let mut cigar = Self::new();
        for run in operators.chunk_by(|a, b| a == b) {
            let n = i32::try_from(run.len())
                .map_err(|_| "CIGAR run exceeds Java int range".to_owned())?;
            cigar.add(CigarElement::new(n, run[0])?);
        }
        Ok(cigar)
    }

    pub fn fromCigarString(text: &str) -> Result<Self, String> {
        TextCigarCodec::decode(text)
    }
    pub fn iterator(&self) -> slice::Iter<'_, CigarElement> {
        self.elements.iter()
    }
    pub fn containsOperator(&self, op: CigarOperator) -> bool {
        self.elements.iter().any(|e| e.getOperator() == op)
    }
    pub fn getFirstCigarElement(&self) -> Option<&CigarElement> {
        self.elements.first()
    }
    pub fn getLastCigarElement(&self) -> Option<&CigarElement> {
        self.elements.last()
    }
    pub fn isLeftClipped(&self) -> bool {
        self.getFirstCigarElement()
            .is_some_and(|e| e.getOperator().isClipping())
    }
    pub fn isRightClipped(&self) -> bool {
        self.getLastCigarElement()
            .is_some_and(|e| e.getOperator().isClipping())
    }
    pub fn isClipped(&self) -> bool {
        self.isLeftClipped() || self.isRightClipped()
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    /// ArrayList hash with operator identities indexed by BAM opcode.
    pub fn hashCodeWithOperatorHashes(&self, hashes: &[i32; 9]) -> i32 {
        self.elements.iter().fold(1i32, |h, element| {
            h.wrapping_mul(31)
                .wrapping_add(element.hashCodeWithOperatorHashes(hashes))
        })
    }

    /// Stable native value using operator ordinals for enum identity.
    pub fn hashCode(&self) -> i32 {
        self.hashCodeWithOperatorHashes(&[0, 1, 2, 3, 4, 5, 6, 7, 8])
    }

    pub fn toString(&self) -> String {
        TextCigarCodec::encode(self)
    }
}

impl fmt::Display for Cigar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.toString())
    }
}

impl<'a> IntoIterator for &'a Cigar {
    type Item = &'a CigarElement;
    type IntoIter = slice::Iter<'a, CigarElement>;
    fn into_iter(self) -> Self::IntoIter {
        self.iterator()
    }
}
