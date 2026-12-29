//! Framed CRAM name-token columns. A repeated column shares the decoded
//! bytes with its source and has an independent read cursor.
#![allow(non_snake_case)]
use super::super::{range::RangeDecode, rans::RANSNx16Decode, CompressionUtils as U};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::cram::CRAMException;
use std::{
    io::{self, Cursor, ErrorKind},
    rc::Rc,
};

type Stream = Cursor<Rc<[u8]>>;
type Column = [Option<Stream>; TokenStreams::TOTAL_TOKEN_TYPES];

pub struct TokenStreams {
    columns: Vec<Column>,
}

impl TokenStreams {
    pub const TOKEN_TYPE: u8 = 0;
    pub const TOKEN_STRING: u8 = 1;
    pub const TOKEN_CHAR: u8 = 2;
    pub const TOKEN_DIGITS0: u8 = 3;
    pub const TOKEN_DZLEN: u8 = 4;
    pub const TOKEN_DUP: u8 = 5;
    pub const TOKEN_DIFF: u8 = 6;
    pub const TOKEN_DIGITS: u8 = 7;
    pub const TOKEN_DELTA: u8 = 8;
    pub const TOKEN_DELTA0: u8 = 9;
    pub const TOKEN_MATCH: u8 = 10;
    pub const TOKEN_NOP: u8 = 11;
    pub const TOKEN_END: u8 = 12;
    pub const TOTAL_TOKEN_TYPES: usize = 13;
    pub const TYPE_TOKEN_FLAG_MASK: u8 = 0x3f;
    pub const DUP_PREVIOUS_STREAM_FLAG_MASK: u8 = 0x40;
    pub const NEW_POSITION_FLAG_MASK: u8 = 0x80;

    pub fn new(input: &mut &[u8], use_arith: i32, num_names: i32) -> io::Result<Self> {
        Self::withSharedRansDecoder(input, use_arith, num_names, &mut RANSNx16Decode::new())
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub fn withSharedRansDecoder(
        input: &mut &[u8],
        use_arith: i32,
        num_names: i32,
        rans: &mut RANSNx16Decode,
    ) -> io::Result<Self> {
        let mut streams = Self {
            columns: vec![Column::default(); 30],
        };
        // See EQH-CRAM-AHEAD
        let mut left = 2 * 1024 * 1024usize;
        let mut position = -1;
        while !input.is_empty() {
            let flags = byte(input)?;
            let kind = flags & Self::TYPE_TOKEN_FLAG_MASK;
            if kind > Self::TOKEN_END {
                return Err(cram(format!(
                    "Invalid name tokenizer token stream type: {kind}"
                )));
            }
            if flags & Self::NEW_POSITION_FLAG_MASK != 0 {
                position += 1;
                if rans.tables.speculative() && position >= 25 {
                    return Err(ErrorKind::Unsupported.into());
                }
                if position as usize == streams.columns.len() {
                    streams
                        .columns
                        .resize_with(streams.columns.len() + 4, Column::default);
                }
                // An omitted TYPE contains the first payload's type followed
                // by as many MATCH markers as the column can consume.
                if kind != Self::TOKEN_TYPE {
                    let mut types = U::allocateByteBuffer(num_names)?;
                    let (first, rest) = types
                        .split_first_mut()
                        .ok_or_else(|| thrown::index(ErrorKind::InvalidData))?;
                    *first = kind;
                    rest.fill(Self::TOKEN_MATCH);
                    streams.columns[position as usize][0] = Some(Cursor::new(Rc::from(types)));
                }
            }
            let stream = if flags & Self::DUP_PREVIOUS_STREAM_FLAG_MASK != 0 {
                let source = i32::from(byte(input)?);
                let source_type = i32::from(byte(input)?);
                streams
                    .getStream(source, source_type)?
                    .ok_or_else(|| {
                        let message = "Cannot invoke \"java.nio.ByteBuffer.duplicate()\" because \"this.tokenStreams[dupPosition][dupType]\" is null";
                        thrown::null_pointer(ErrorKind::InvalidData, message)
                    })?
                    .clone()
            } else {
                let size = U::readUint7(input)?;
                if size < 0 {
                    return Err(thrown::negative_size(
                        ErrorKind::InvalidData,
                        size.to_string(),
                    ));
                }
                let (payload, rest) = input
                    .split_at_checked(size as usize)
                    .ok_or_else(underflow)?;
                *input = rest;
                let bytes = if use_arith != 0 {
                    if rans.tables.speculative() {
                        RangeDecode::predict(payload)?
                    } else {
                        RangeDecode::new().uncompress(payload)?
                    }
                } else {
                    rans.uncompress(payload)?
                };
                if rans.tables.speculative() {
                    left = left
                        .checked_sub(bytes.len())
                        .ok_or(ErrorKind::Unsupported)?;
                }
                Cursor::new(Rc::from(bytes))
            };
            streams.getStreamsForPosMut(position)?[kind as usize] = Some(stream);
        }
        Ok(streams)
    }

    pub fn getStreamsForPos(&self, position: i32) -> io::Result<&Column> {
        self.columns
            .get(position as usize)
            .ok_or_else(|| bounds(position, self.columns.len()))
    }
    pub fn getStreamsForPosMut(&mut self, position: i32) -> io::Result<&mut Column> {
        let count = self.columns.len();
        self.columns
            .get_mut(position as usize)
            .ok_or_else(|| bounds(position, count))
    }
    pub fn getStream(&self, position: i32, kind: i32) -> io::Result<Option<&Stream>> {
        self.getStreamsForPos(position)?
            .get(kind as usize)
            .map(Option::as_ref)
            .ok_or_else(|| bounds(kind, Self::TOTAL_TOKEN_TYPES))
    }
    pub fn getStreamMut(&mut self, position: i32, kind: i32) -> io::Result<Option<&mut Stream>> {
        self.getStreamsForPosMut(position)?
            .get_mut(kind as usize)
            .map(Option::as_mut)
            .ok_or_else(|| bounds(kind, Self::TOTAL_TOKEN_TYPES))
    }
}
fn byte(input: &mut &[u8]) -> io::Result<u8> {
    let (&b, rest) = input.split_first().ok_or_else(underflow)?;
    *input = rest;
    Ok(b)
}
fn cram(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, CRAMException::withMessage(message))
}
fn underflow() -> io::Error {
    thrown::underflow(ErrorKind::UnexpectedEof)
}
fn bounds(index: i32, length: usize) -> io::Error {
    thrown::array_index(
        ErrorKind::InvalidData,
        format!("Index {index} out of bounds for length {length}"),
    )
}
