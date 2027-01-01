//! CRAM 3.1 name decoding with references to earlier tokenized names.
#![allow(non_snake_case)]
use super::super::rans::RANSNx16Decode;
use super::TokenStreams as T;
use crate::htsjdk::{
    beta::plugin::HtsVersion,
    samtools::{cram::CRAMException, util::decode_utf8},
};
use std::{
    io::{self, Cursor, ErrorKind},
    rc::Rc,
};

struct DecodedName {
    values: Vec<String>,
    // Stable offsets into the output, excluding the separator.
    bytes: std::ops::Range<usize>,
}
type Tokens = Rc<DecodedName>;
type Stream = Cursor<Rc<[u8]>>;

#[derive(Default)]
pub struct NameTokenisationDecode {
    rans: RANSNx16Decode,
}
impl NameTokenisationDecode {
    pub const NAME_SEPARATOR: u8 = 0;
    pub const DEFAULT_POSITION_ALLOCATION: i32 = 30;
    pub fn new() -> Self {
        Self::default()
    }

    pub fn uncompress(&mut self, mut input: &[u8], separator: u8) -> io::Result<Vec<u8>> {
        self.uncompressBuffer(&mut input, separator)
    }

    pub(crate) fn uncompressBuffer(
        &mut self,
        input: &mut &[u8],
        separator: u8,
    ) -> io::Result<Vec<u8>> {
        let length = i32::from_le_bytes(take(input)?);
        let count = i32::from_le_bytes(take(input)?);
        let [arith] = take(input)?;
        let mut streams = T::withSharedRansDecoder(input, i32::from(arith), count, &mut self.rans)?;
        if count < 0 {
            return Err(invalid(format!("Illegal Capacity: {count}")));
        }
        if length < 0 {
            return Err(invalid(format!("capacity < 0: ({length} < 0)")));
        }
        let mut names = Vec::new();
        let mut out = Vec::with_capacity((length as usize).min(65536));
        for _ in 0..count {
            let tokens = decodeSingleName(&mut streams, &names, &mut out, length as usize)?;
            if out.len() == length as usize {
                return Err(overflow());
            }
            out.push(separator);
            names.push(tokens);
        }
        // The writer records the input limit, even for a trailing fragment
        // which had no terminator. Return the full zero-filled array.
        out.resize(length as usize, 0);
        Ok(out)
    }
}

fn decodeSingleName(
    streams: &mut T,
    previous: &[Tokens],
    out: &mut Vec<u8>,
    limit: usize,
) -> io::Result<Tokens> {
    let reference_type = byte(streams, 0, T::TOKEN_TYPE)?;
    let distance = integer(streams, 0, reference_type)?;
    let reference = (previous.len() as i32).wrapping_sub(distance);
    if reference_type == T::TOKEN_DUP {
        let source = at(previous, reference)?;
        if source.bytes.len() > limit - out.len() {
            return Err(overflow());
        }
        out.extend_from_within(source.bytes.clone());
        return Ok(Rc::clone(source));
    }
    if reference_type != T::TOKEN_DIFF {
        return Err(cram(format!(
            "Invalid nameType {}. nameType must be either TOKEN_DIFF or TOKEN_DUP",
            reference_type as i8
        )));
    }
    let mut tokens =
        Vec::with_capacity(NameTokenisationDecode::DEFAULT_POSITION_ALLOCATION as usize);
    loop {
        let pos = tokens.len() as i32 + 1;
        let ty = byte(streams, pos, T::TOKEN_TYPE)?;
        let value = match ty {
            T::TOKEN_CHAR => {
                // Java widens the signed byte before narrowing it to char.
                let c = byte(streams, pos, ty)? as i8 as u16;
                char::from_u32(u32::from(c))
                    .unwrap_or(char::REPLACEMENT_CHARACTER)
                    .to_string()
            }
            T::TOKEN_STRING => readString(stream(streams, pos, ty)?)?,
            T::TOKEN_DIGITS | T::TOKEN_DIGITS0 => getDigitsToken(streams, pos, ty)?,
            T::TOKEN_DELTA | T::TOKEN_DELTA0 => {
                getDeltaToken(streams, pos, ty, previous, reference)?
            }
            T::TOKEN_MATCH => at(&at(previous, reference)?.values, pos - 1)?.clone(),
            T::TOKEN_END | T::TOKEN_NOP => String::new(),
            _ => {
                return Err(cram(format!(
                    "Invalid tokenType : {}. tokenType must be one of the valid token types",
                    ty as i8
                )))
            }
        };
        tokens.push(value);
        if ty == T::TOKEN_END {
            // Finish decoding first so malformed tokens still take precedence
            // over insufficient destination space, as in the Java reader.
            let start = out.len();
            for token in &tokens {
                if token.len() > limit - out.len() {
                    return Err(overflow());
                }
                out.extend_from_slice(token.as_bytes());
            }
            return Ok(Rc::new(DecodedName {
                values: tokens,
                bytes: start..out.len(),
            }));
        }
    }
}
fn getDigitsToken(streams: &mut T, pos: i32, ty: u8) -> io::Result<String> {
    let value = (integer(streams, pos, ty)? as u32).to_string();
    Ok(if ty == T::TOKEN_DIGITS0 {
        leftPadWith0(value, byte(streams, pos, T::TOKEN_DZLEN)? as usize)
    } else {
        value
    })
}

fn getDeltaToken(
    streams: &mut T,
    pos: i32,
    ty: u8,
    previous: &[Tokens],
    reference: i32,
) -> io::Result<String> {
    let prior = at(&at(previous, reference)?.values, pos - 1)?;
    let number = HtsVersion::parseInt(prior).ok_or_else(|| {
        let expected = if ty == T::TOKEN_DELTA {
            "DIGITS or DELTA"
        } else {
            "DIGITS0 or DELTA0"
        };
        cram(format!(
            "The token in the prior name must be of type {expected}"
        ))
    })?;
    let value = number
        .wrapping_add(i32::from(byte(streams, pos, ty)?))
        .to_string();

    Ok(if ty == T::TOKEN_DELTA0 {
        leftPadWith0(value, prior.encode_utf16().count())
    } else {
        value
    })
}

fn leftPadWith0(value: String, width: usize) -> String {
    // Digits and signed decimal deltas are ASCII, including a possible minus sign.
    if value.len() >= width {
        value
    } else {
        format!("{value:0>width$}")
    }
}

fn stream(streams: &mut T, position: i32, kind: u8) -> io::Result<&mut Stream> {
    streams
        .getStreamMut(position, i32::from(kind as i8))?
        .ok_or_else(|| invalid("NullPointerException"))
}
fn byte(streams: &mut T, position: i32, kind: u8) -> io::Result<u8> {
    let [value] = read(stream(streams, position, kind)?)?;
    Ok(value)
}
fn integer(streams: &mut T, position: i32, kind: u8) -> io::Result<i32> {
    Ok(i32::from_le_bytes(read(stream(streams, position, kind)?)?))
}
fn readString(stream: &mut Stream) -> io::Result<String> {
    let position = stream.position() as usize;
    let remaining = &stream.get_ref()[position..];
    let count = remaining
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| invalid("IndexOutOfBoundsException"))?;
    let value = decode_utf8(remaining[..count].to_vec());
    stream.set_position((position + count + 1) as u64);
    Ok(value)
}
fn read<const N: usize>(stream: &mut Stream) -> io::Result<[u8; N]> {
    let pos = stream.position() as usize;
    let value = take(&mut &stream.get_ref()[pos..])?;
    stream.set_position((pos + N) as u64);
    Ok(value)
}
fn take<const N: usize>(input: &mut &[u8]) -> io::Result<[u8; N]> {
    let (bytes, rest) = input
        .split_first_chunk::<N>()
        .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "BufferUnderflowException"))?;
    *input = rest;
    Ok(*bytes)
}
fn at<T>(items: &[T], index: i32) -> io::Result<&T> {
    items.get(index as usize).ok_or_else(|| {
        invalid(format!(
            "Index {index} out of bounds for length {}",
            items.len()
        ))
    })
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.into())
}
fn cram(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, CRAMException::withMessage(message))
}
fn overflow() -> io::Error {
    io::Error::new(ErrorKind::WriteZero, "BufferOverflowException")
}
