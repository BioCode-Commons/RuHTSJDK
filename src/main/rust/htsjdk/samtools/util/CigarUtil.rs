/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! CIGAR clipping, alignment updates and expanded operator arrays.
//! Clipping coordinates are one-based from the sequencer's end of origin.
#![allow(non_snake_case)]

use super::{
    super::{Cigar, CigarElement, CigarOperator as Op, SAMRecord, SAMTag, TextCigarCodec},
    CoordMath, Log,
};
use std::fmt::{Display, Write as _};

pub struct CigarUtil;

impl CigarUtil {
    pub fn clipEndOfRead(
        clip_from: i32,
        old: &[CigarElement],
        clipping: Op,
    ) -> Result<Vec<CigarElement>, String> {
        check_operator(clipping)?;
        let clipped = CoordMath::getLength(clip_from, Cigar::getReadLengthFromElements(old));
        let last = old.last().ok_or("Index -1 out of bounds for length 0")?;
        let trailing = if last.getOperator() == Op::H {
            last.getLength()
        } else {
            0
        };
        let mut result = Vec::new();
        let mut pos = 1i32;
        for &element in old {
            let op = element.getOperator();
            let length = if op.consumesReadBases() {
                element.getLength()
            } else {
                0
            };
            let end = pos.wrapping_add(length).wrapping_sub(1);
            if end < clip_from.wrapping_sub(1) {
                result.push(element);
                pos = end.wrapping_add(1);
                continue;
            }
            let relative = clip_from.wrapping_sub(pos);
            let mut amount = if clipping == Op::H {
                clipped.wrapping_add(trailing)
            } else {
                clipped
            };
            if op.consumesReadBases() {
                let retain = op.consumesReferenceBases() || clipping == Op::H;
                if retain && relative > 0 {
                    result.push(CigarElement::new(relative, op)?);
                }
                if !retain || op == clipping {
                    amount = clipped.wrapping_add(relative);
                }
            } else if relative != 0 {
                return Err(format!(
                    "Unexpected non-0 relativeClippedPosition {relative}"
                ));
            }
            result.push(CigarElement::new(amount, clipping)?);
            if clipping == Op::S && trailing > 0 {
                result.push(CigarElement::new(trailing, Op::H)?);
            }
            break;
        }
        Ok(result)
    }

    pub fn softClipEndOfRead(
        clip_from: i32,
        old: &[CigarElement],
    ) -> Result<Vec<CigarElement>, String> {
        Self::clipEndOfRead(clip_from, old, Op::S)
    }

    pub fn softClip3PrimeEndOfRead(record: &mut SAMRecord, clip_from: i32) -> Result<(), String> {
        Self::clip3PrimeEndOfRead(record, clip_from, Op::S)
    }

    /// Preserve the Java mutation order. In particular, a failed hard clip
    /// can leave the new start and CIGAR installed before checking qualities.
    pub fn clip3PrimeEndOfRead(
        record: &mut SAMRecord,
        clip_from: i32,
        clipping: Op,
    ) -> Result<(), String> {
        check_operator(clipping)?;
        let cigar = record.getCigarOrNull().map_err(|e| e.to_string())?.ok_or(
            "Cannot invoke \"htsjdk.samtools.Cigar.getCigarElements()\" because \"cigar\" is null",
        )?;
        if !valid(record, cigar, true)? {
            return Ok(());
        }
        let negative = record.getReadNegativeStrandFlag();
        let original_read = record.getReadLength();
        let original_reference = cigar.getReferenceLength();
        let mut old = cigar.getCigarElements().to_vec();
        if negative {
            old.reverse();
        }
        let mut elements = Self::clipEndOfRead(clip_from, &old, clipping)?;
        if negative {
            elements.reverse();
        }
        let next = Cigar::fromCigarElements(elements);
        let reference = next.getReferenceLength();
        if negative {
            let change = original_reference.wrapping_sub(reference);
            if change > 0 {
                record.setAlignmentStart(record.getAlignmentStart().wrapping_add(change));
            } else if change < 0 {
                return Err(format!("The clipped length {reference} is longer than the old unclipped length {original_reference}"));
            }
        }
        let mapped = next.getCigarElements().iter().any(|e| {
            let op = e.getOperator();
            op.consumesReadBases() && op.consumesReferenceBases()
        });
        record.setCigar(next);

        if clipping == Op::H {
            let bases = record
                .getReadBases()
                .ok_or("Cannot read the array length because \"bases\" is null")?;
            let qualities = record
                .getBaseQualities()
                .ok_or("Cannot read the array length because \"baseQualities\" is null")?;
            for (name, size) in [("bases", bases.len()), ("baseQualities", qualities.len())] {
                if original_read != size as i32 {
                    let original = if negative {
                        old.iter()
                            .rev()
                            .map(CigarElement::toString)
                            .collect::<String>()
                    } else {
                        old.iter().map(CigarElement::toString).collect::<String>()
                    };
                    return Err(format!("length of {name} array ({size}) does not match length expected based on cigar ({original})"));
                }
            }
            let keep = clip_from.wrapping_sub(1);
            let bases = clipped_bytes(bases, keep, negative)?;
            let qualities = clipped_bytes(qualities, keep, negative)?;
            record.setReadBases(bases);
            record.setBaseQualities(qualities);
        }
        if reference != original_reference {
            for key in [SAMTag::NM, SAMTag::MD, SAMTag::UQ] {
                record.setAttribute(key, None).map_err(|e| e.to_string())?;
            }
        }
        if !mapped {
            record.setReadUnmappedFlag(true);
            record.setCigarString(SAMRecord::NO_ALIGNMENT_CIGAR);
            record
                .setReferenceIndex(SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX)
                .map_err(|e| e.to_string())?;
            record.setAlignmentStart(SAMRecord::NO_ALIGNMENT_START);
            record.setMappingQuality(SAMRecord::NO_MAPPING_QUALITY);
            record.setInferredInsertSize(0);
            return Ok(());
        }
        let next = record.getCigar().map_err(|e| e.to_string())?;
        if !valid(record, next, false)? {
            return Err(format!(
                "Invalid new Cigar: {next} ({}) for {}",
                list_text(&old),
                record.getReadName().unwrap_or("null")
            ));
        }
        if record.getReadLength() != next.getReadLength() {
            return Err(format!(
                "new Cigar: {next} implies different read base than record ({})",
                record.getReadLength()
            ));
        }
        let bases=record.getReadBases().ok_or("Cannot read the array length because the return value of \"htsjdk.samtools.SAMRecord.getReadBases()\" is null")?;
        let qualities=record.getBaseQualities().ok_or("Cannot read the array length because the return value of \"htsjdk.samtools.SAMRecord.getBaseQualities()\" is null")?;
        if bases.len() != qualities.len() {
            // The Java suffix is a VM-specific byte-array identity.
            return Err(format!(
                "new read bases have different length ({}) than new base qualities ({})",
                bases.len(),
                qualities.len()
            ));
        }
        Ok(())
    }

    pub fn addClippedBasesToEndsOfCigar(
        cigar: &Cigar,
        negative: bool,
        three_prime: i32,
        five_prime: i32,
        clipping: Op,
    ) -> Result<Cigar, String> {
        check_operator(clipping)?;
        let mut result = cigar.getCigarElements().to_vec();
        if negative {
            result.reverse();
        }
        if three_prime > 0 {
            let mut amount = three_prime;
            let last = result.last().ok_or("Index -1 out of bounds for length 0")?;
            if last.getOperator() == clipping {
                amount = amount.wrapping_add(last.getLength());
                result.pop();
            }
            result.push(CigarElement::new(amount, clipping)?);
        }
        if five_prime > 0 {
            let mut amount = five_prime;
            let first = result.first().ok_or("Index 0 out of bounds for length 0")?;
            // At this end HTSJDK combines either existing clipping operator.
            if first.getOperator().isClipping() {
                amount = amount.wrapping_add(first.getLength());
                result.remove(0);
            }
            result.insert(0, CigarElement::new(amount, clipping)?);
        }
        if negative {
            result.reverse();
        }
        Ok(Cigar::fromCigarElements(result))
    }

    pub fn addSoftClippedBasesToEndsOfCigar(
        cigar: &Cigar,
        negative: bool,
        three_prime: i32,
        five_prime: i32,
    ) -> Result<Cigar, String> {
        Self::addClippedBasesToEndsOfCigar(cigar, negative, three_prime, five_prime, Op::S)
    }

    pub fn cigarArrayFromElements(elements: &[CigarElement]) -> Result<Vec<char>, String> {
        let total = elements
            .iter()
            .fold(0i32, |sum, element| sum.wrapping_add(element.getLength()));
        let length = array_length(total)?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(length)
            .map_err(|e| e.to_string())?;
        for &element in elements {
            let end = result.len() + element.getLength() as usize;
            if end > length {
                return Err(format!("Index {length} out of bounds for length {length}"));
            }
            result.resize(end, char::from(element.getOperator().enumToCharacter()));
        }
        Ok(result)
    }
    pub fn cigarArrayFromString(text: &str) -> Result<Vec<char>, String> {
        Self::cigarArrayFromElements(TextCigarCodec::decode(text)?.getCigarElements())
    }
    /// Dashes are ignored. An empty array emits the upstream zero-count
    /// sentinel followed by a NUL character.
    pub fn cigarStringFromArray(cigar: &[char]) -> String {
        let mut result = String::new();
        let mut last = '\0';
        let mut length = 0i32;
        for &op in cigar {
            if op == last {
                length = length.wrapping_add(1);
            } else if op != '-' {
                if last != '\0' {
                    let _ = write!(result, "{length}{last}");
                }
                last = op;
                length = 1;
            }
        }
        let _ = write!(result, "{length}{last}");
        result
    }
}

fn check_operator(op: Op) -> Result<(), String> {
    if op.isClipping() {
        Ok(())
    } else {
        Err(format!(
            "Clipping operator should be SOFT or HARD clip, found {op}"
        ))
    }
}

fn array_length(length: i32) -> Result<usize, String> {
    if length > i32::MAX - 2 {
        return Err("Requested array size exceeds VM limit".into());
    }
    usize::try_from(length).map_err(|_| length.to_string())
}

fn clipped_bytes(data: &[u8], keep: i32, negative: bool) -> Result<Vec<u8>, String> {
    if negative {
        let start = (data.len() as i32).wrapping_sub(keep);
        if keep < 0 {
            return Err(format!("{start} > {}", data.len()));
        }
        return data
            .get(start as usize..)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| {
                format!(
                    "arraycopy: source index {start} out of bounds for byte[{}]",
                    data.len()
                )
            });
    }
    let n = array_length(keep)?;
    let mut copied = Vec::new();
    copied.try_reserve_exact(n).map_err(|e| e.to_string())?;
    copied.extend_from_slice(&data[..n.min(data.len())]);
    copied.resize(n, 0);
    Ok(copied)
}

fn list_text(items: &[impl Display]) -> String {
    format!(
        "[{}]",
        items
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn valid(record: &SAMRecord, cigar: &Cigar, old: bool) -> Result<bool, String> {
    let log = Log::getInstance("CigarUtil");
    let sam = || record.toString().map_err(|e| e.to_string());
    if cigar.isEmpty() {
        if old {
            if !record.getReadUnmappedFlag() {
                log.warn([format!("Cigar is empty for read {}", sam()?)]);
            }
        } else {
            log.error(["Empty new cigar"]);
        }
        return Ok(false);
    }
    if record.getReadUnmappedFlag() {
        log.info([format!(
            "Unmapped read with cigar: {} ({}/{cigar})",
            record.getReadName().unwrap_or("null"),
            record.getCigarString().unwrap_or("null")
        )]);
    }
    if let Some(errors) = cigar
        .isValid(record.getReadName(), -1)
        .filter(|v| !v.is_empty())
    {
        let label = if old {
            " "
        } else {
            " for new cigar with clipped adapter "
        };
        log.error([format!(
            "Invalid cigar for read {}{label} ({}/{cigar}) {}",
            sam()?,
            record.getCigarString().unwrap_or("null"),
            list_text(&errors)
        )]);
        return Ok(false);
    }
    if record.getReadLength() != cigar.getReadLength() {
        let label = if old { " oldCigar " } else { " " };
        log.error([format!(
            "{} read length does not = cigar length {}{label}{} cigar:{cigar}",
            record.getReadLength(),
            cigar.getReferenceLength(),
            sam()?
        )]);
        return Ok(false);
    }
    Ok(true)
}
