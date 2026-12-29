//! CRAM 3.1 name tokenization with per-column codec trials.
#![allow(non_snake_case)]
use super::super::{
    range::{RangeEncode, RangeParams},
    rans::{RANSNx16Encode, RANSNx16Params as Params},
    CompressionUtils,
};
use super::TokenStreams as T;
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::cram::CRAMException;
use std::{
    collections::HashMap,
    io::{self, ErrorKind},
};

// Equivalence: EQH-CRAM-NAMES
// Descriptors used only while distributing a block. The complete name owns
// any replacement text produced by UTF-8 decoding. A token borrows its
// original spelling, even for MATCH and DELTA comparisons with the next row.
struct Token<'a> {
    kind: u8,
    text: &'a str,
    number: i32,
}

type Column = [Vec<u8>; T::TOTAL_TOKEN_TYPES];

// The two encoders use identical bit values for these transforms and try
// their combinations in the same order. A tie keeps the first candidate.
const PACK: i32 = Params::PACK_FLAG_MASK;
const ORDER: i32 = Params::ORDER_FLAG_MASK;
const RLE: i32 = Params::RLE_FLAG_MASK;
const STRIPE: i32 = Params::STRIPE_FLAG_MASK;
const FLAGS: [&[i32]; T::TOTAL_TOKEN_TYPES] = [
    &[PACK | RLE, 0],
    &[PACK | ORDER, ORDER, 0],
    &[0],
    &[PACK | STRIPE, 0],
    &[0],
    &[PACK | RLE | STRIPE],
    &[PACK | STRIPE],
    &[PACK | RLE | STRIPE],
    &[0],
    &[PACK],
    &[0],
    &[0],
    &[0],
];

#[derive(Default)]
pub struct NameTokenisationEncode {
    rans: RANSNx16Encode,
}

impl NameTokenisationEncode {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn compress(
        &mut self,
        input: &[u8],
        use_arith: bool,
        separator: u8,
    ) -> io::Result<Vec<u8>> {
        self.compressBuffer(input, &mut 0, use_arith, separator)
    }

    /// The entire input up to the buffer limit is needed for the stored
    /// size. Only complete names from the initial position are tokenized.
    pub fn compressBuffer(
        &mut self,
        input: &[u8],
        position: &mut usize,
        use_arith: bool,
        separator: u8,
    ) -> io::Result<Vec<u8>> {
        let data = input.get(*position..).ok_or_else(|| {
            thrown::argument(
                ErrorKind::InvalidInput,
                format!("newPosition > limit: ({} > {})", *position, input.len()),
            )
        })?;
        *position = input.len();
        let size =
            i32::try_from(input.len()).map_err(|_| invalid("Input exceeds Java buffer length"))?;
        let mut names = data.split(|&b| b == separator);
        // split always has a final fragment, either empty or unterminated.
        names.next_back();
        let names: Vec<_> = names.map(String::from_utf8_lossy).collect();
        if names.is_empty() {
            return Err(cram(CRAMException::withMessage(
                "Name tokenizer input format requires a separator-delimited name list. No delimited names found in input.")));
        }
        let mut rows = Vec::with_capacity(names.len());
        let mut seen = HashMap::with_capacity(names.len());
        let mut frequencies = [0i32; 256];
        let mut width = 0;
        for (index, name) in names.iter().enumerate() {
            let name = name.as_ref();
            let tokens = if let Some(&first) = seen.get(name) {
                let distance: usize = index - first;
                vec![Token {
                    kind: T::TOKEN_DUP,
                    text: "",
                    number: distance as i32,
                }]
            } else {
                let previous = rows.last().map(Vec::as_slice).unwrap_or_default();
                let tokens = tokenise(name, index, previous, &mut frequencies)?;
                seen.insert(name, index);
                width = width.max(tokens.len());
                tokens
            };
            rows.push(tokens);
        }
        let limit = size.wrapping_mul(2).wrapping_add(10000);
        if limit < 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("capacity < 0: ({limit} < 0)"),
            ));
        }
        let mut out = Vec::new();
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(rows.len() as i32).to_le_bytes());
        out.push(u8::from(use_arith));
        let mut registry = HashMap::<Vec<u8>, (u8, u8)>::new();
        for pos in 0..width {
            let column = distribute(&rows, pos);
            let types = &column[0];
            let omit_type = types.len() > 1
                && types[1..].iter().all(|&x| x == T::TOKEN_MATCH)
                && column[1..].iter().any(|value| !value.is_empty());
            let mut prefix = T::NEW_POSITION_FLAG_MASK;
            for (kind, stream) in column.iter().enumerate() {
                if stream.is_empty() || (kind == 0 && omit_type) {
                    continue;
                }
                let encoded = self.smallest(stream, use_arith, kind)?;
                let header = prefix | kind as u8;
                prefix = 0;
                if let Some(&(previous, ty)) = registry.get(&encoded) {
                    out.extend_from_slice(&[
                        header | T::DUP_PREVIOUS_STREAM_FLAG_MASK,
                        previous,
                        ty,
                    ]);
                } else {
                    out.push(header);
                    CompressionUtils::writeUint7(encoded.len() as i32, &mut out)?;
                    out.extend_from_slice(&encoded);
                    if encoded.len() > 4 {
                        registry.insert(encoded, (pos as u8, kind as u8));
                    }
                }
                if out.len() > limit as usize {
                    return Err(overflow());
                }
            }
        }
        Ok(out)
    }

    fn smallest(&mut self, input: &[u8], use_arith: bool, kind: usize) -> io::Result<Vec<u8>> {
        let mut best = None::<Vec<u8>>;
        for &flags in FLAGS[kind] {
            if flags & ORDER != 0 && input.len() < 100 {
                continue;
            }
            if flags & STRIPE != 0 && !input.len().is_multiple_of(4) {
                continue;
            }
            let encoded = self.trial(input, use_arith, flags)?;
            if best.as_ref().is_none_or(|b| encoded.len() < b.len()) {
                best = Some(encoded);
            }
        }
        // Compare to the original size before adding the CAT framing.
        match best {
            Some(encoded) if encoded.len() <= input.len() => Ok(encoded),
            _ => self.trial(input, use_arith, Params::CAT_FLAG_MASK),
        }
    }

    fn trial(&mut self, input: &[u8], use_arith: bool, flags: i32) -> io::Result<Vec<u8>> {
        if use_arith {
            RangeEncode::new().compress(input, RangeParams::new(flags))
        } else {
            self.rans.compress(input, Params::new(flags))
        }
    }
}

// Equivalence: EQH-CRAM-NAMES
fn tokenise<'a>(
    name: &'a str,
    index: usize,
    previous: &[Token<'_>],
    frequencies: &mut [i32; 256],
) -> io::Result<Vec<Token<'a>>> {
    let mut tokens = Vec::with_capacity(previous.len().max(4));
    tokens.push(Token {
        kind: T::TOKEN_DIFF,
        text: "",
        number: i32::from(index != 0),
    });
    let bytes = name.as_bytes();
    let mut offset = 0;
    while offset < bytes.len() {
        let start = offset;
        let word = bytes[start].is_ascii_alphanumeric();
        while offset < bytes.len()
            && bytes[offset].is_ascii_alphanumeric() == word
            && (!word || offset - start < 9)
        {
            offset += 1;
        }
        // Non-ASCII bytes belong to the same non-alphanumeric group, so
        // no UTF-8 code point is split across the resulting boundaries.
        let fragment = &name[start..offset];
        let numeric = fragment.bytes().all(|c| c.is_ascii_digit());
        let mut kind = if numeric {
            if fragment.starts_with('0') {
                T::TOKEN_DIGITS0
            } else {
                T::TOKEN_DIGITS
            }
        } else if fragment.encode_utf16().count() == 1 {
            T::TOKEN_CHAR
        } else {
            T::TOKEN_STRING
        };
        let pos = tokens.len();
        if previous.len() > pos + 1 {
            let prior = &previous[pos];
            let value = prior.text;
            let prior_type = prior.kind;
            if value == fragment {
                kind = T::TOKEN_MATCH;
            } else if (kind == T::TOKEN_DIGITS
                && matches!(prior_type, T::TOKEN_DIGITS | T::TOKEN_DELTA))
                || (kind == T::TOKEN_DIGITS0
                    && value.len() == fragment.len()
                    && matches!(prior_type, T::TOKEN_DIGITS0 | T::TOKEN_DELTA0))
            {
                let delta = number(fragment)? - number(value)?;
                let freq = frequencies.get_mut(pos).ok_or_else(|| {
                    thrown::array_index(
                        ErrorKind::InvalidInput,
                        format!("Index {pos} out of bounds for length 256"),
                    )
                })?;
                *freq += 1;
                if (0..256).contains(&delta) && *freq > index as i32 / 2 {
                    let ty = if kind == T::TOKEN_DIGITS {
                        T::TOKEN_DELTA
                    } else {
                        T::TOKEN_DELTA0
                    };
                    tokens.push(Token {
                        kind: ty,
                        text: fragment,
                        number: delta,
                    });
                    continue;
                }
            }
        }
        // Numeric fragments contain at most nine ASCII digits.
        let value = if numeric && kind != T::TOKEN_MATCH {
            number(fragment)?
        } else {
            0
        };
        tokens.push(Token {
            kind,
            text: fragment,
            number: value,
        });
    }
    tokens.push(Token {
        kind: T::TOKEN_END,
        text: "",
        number: 0,
    });
    Ok(tokens)
}

fn number(value: &str) -> io::Result<i32> {
    value.parse().map_err(|_| {
        thrown::number(
            ErrorKind::InvalidInput,
            format!("For input string: \"{value}\""),
        )
    })
}

// Equivalence: EQH-CRAM-NAMES
fn distribute(rows: &[Vec<Token<'_>>], pos: usize) -> Column {
    let mut column = Column::default();
    for row in rows {
        let Some(token) = row.get(pos) else {
            continue;
        };
        let kind = token.kind;
        column[0].push(kind);
        let slot = &mut column[kind as usize];
        match kind {
            T::TOKEN_DIFF | T::TOKEN_DUP | T::TOKEN_DIGITS | T::TOKEN_DIGITS0 => {
                slot.extend_from_slice(&token.number.to_le_bytes());
                if kind == T::TOKEN_DIGITS0 {
                    let digits = token.text;
                    column[T::TOKEN_DZLEN as usize].push(digits.len() as u8);
                }
            }
            T::TOKEN_CHAR => {
                let value = token.text;
                slot.push(value.encode_utf16().next().unwrap_or_default() as u8);
            }
            T::TOKEN_STRING => {
                let value = token.text;
                slot.extend(
                    value
                        .chars()
                        .map(|c| if c.is_ascii() { c as u8 } else { b'?' }),
                );
                slot.push(0);
            }
            T::TOKEN_DELTA | T::TOKEN_DELTA0 => slot.push(token.number as u8),
            T::TOKEN_MATCH | T::TOKEN_END => {}
            _ => unreachable!("only internally generated tokens are distributed"),
        }
    }
    column
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message.into())
}
fn cram(error: CRAMException) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}
fn overflow() -> io::Error {
    thrown::overflow(ErrorKind::WriteZero)
}
