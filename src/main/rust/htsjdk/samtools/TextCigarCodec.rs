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

//! SAM text conversion with structural validation left to `Cigar::isValid`.
#![allow(non_snake_case)]

use super::{util::StringUtil, Cigar, CigarElement, CigarOperator};

pub struct TextCigarCodec;

impl TextCigarCodec {
    pub fn encode(cigar: &Cigar) -> String {
        let mut text = Vec::new();
        Self::append(&mut text, cigar);
        String::from_utf8(text).expect("digits and operators")
    }
    pub(super) fn append(text: &mut Vec<u8>, cigar: &Cigar) {
        if cigar.isEmpty() {
            text.push(b'*');
        }
        for element in cigar {
            StringUtil::append_number(text, element.getLength().into());
            text.push(element.getOperator().enumToCharacter());
        }
    }

    pub fn decode(text: &str) -> Result<Cigar, String> {
        let mut cigar = Cigar::new();
        if text == "*" {
            return Ok(cigar);
        }
        // StringUtil.stringToBytes retains the low byte of each UTF-16 unit.
        let mut bytes = text.encode_utf16().map(|c| c as u8);
        while let Some(first) = bytes.next() {
            if !first.is_ascii_digit() {
                return Err(format!("Malformed CIGAR string: {text}"));
            }
            let mut length = i32::from(first - b'0');
            loop {
                let Some(b) = bytes.next() else {
                    let n = text.encode_utf16().count();
                    return Err(format!("Index {n} out of bounds for length {n}"));
                };
                if b.is_ascii_digit() {
                    length = length.wrapping_mul(10).wrapping_add(i32::from(b - b'0'));
                } else {
                    let op = CigarOperator::characterToEnum(i32::from(b as i8))?;
                    cigar.add(CigarElement::new(length, op)?);
                    break;
                }
            }
        }
        Ok(cigar)
    }
}
