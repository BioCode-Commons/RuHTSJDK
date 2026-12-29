//! CRAM 3.0 rANS 4x8 decoding with reusable context tables.
#![allow(non_snake_case)]
use super::rans_decode::DecodingTables;
use super::{Constants as C, RANSDecode, RANSOrder, Utils};
use crate::htsjdk::samtools::{
    cram::{thrown, CRAMException},
    util::heap_limit,
};
use std::io::{self, ErrorKind};

const SIZE: usize = C::NUMBER_OF_SYMBOLS as usize;
const TOTAL: usize = C::TOTAL_FREQ as usize;
const SHIFT: i32 = C::TOTAL_FREQ_SHIFT;

#[derive(Default)]
pub struct RANS4x8Decode {
    pub(crate) tables: DecodingTables,
}
impl RANS4x8Decode {
    pub fn new() -> Self {
        Self::default()
    }
    /// Decode one complete byte stream. The compressed length excludes the
    /// nine prefix bytes, including both little-endian length fields.
    // Equivalence: EQH-CRAM-AHEAD
    pub fn uncompress(&mut self, input: &[u8]) -> io::Result<Vec<u8>> {
        if input.is_empty() {
            return Ok(Vec::new());
        }
        let len = i32::try_from(input.len()).map_err(|_| {
            io::Error::new(ErrorKind::InvalidInput, "Input exceeds Java array length")
        })?;
        let order = RANSOrder::fromInt(i32::from(input[0] as i8))
            .map_err(|message| io::Error::new(ErrorKind::InvalidInput, message))?;
        let mut cursor = Cursor { input, pos: 1 };
        if cursor.little()? != len - C::RANS_4x8_PREFIX_BYTE_LENGTH {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                CRAMException::withMessage(
                    "Invalid input length detected in a CRAM rans 4x8 input stream.",
                ),
            ));
        }
        let size = cursor.little()?;
        if size < 0 {
            return Err(thrown::negative_size(
                ErrorKind::InvalidInput,
                size.to_string(),
            ));
        }
        heap_limit::check(size as usize)?;
        self.tables.resetDecoderState();
        match order {
            RANSOrder::ZERO => cursor.row(&mut self.tables, 0, false)?,
            RANSOrder::ONE => {
                let mut context = cursor.byte()?;
                let mut remaining = 0;
                loop {
                    cursor.row(&mut self.tables, context, true)?;
                    context = cursor.next_symbol(context, &mut remaining)?;
                    if context == 0 {
                        break;
                    }
                }
            }
        }

        // See EQH-CRAM-AHEAD
        if let Some(written) = self.tables.written.as_deref() {
            if size > 2 * 1024 * 1024 {
                return Err(ErrorKind::Unsupported.into());
            }
            self.decode_states(cursor, size, order, Some(written))
        } else {
            self.decode_states(cursor, size, order, None)
        }
    }

    #[inline(always)]
    fn decode_states(
        &self,
        mut cursor: Cursor<'_>,
        size: i32,
        order: RANSOrder,
        written: Option<&[usize; SIZE]>,
    ) -> io::Result<Vec<u8>> {
        let mut states = [0; 4];
        for state in &mut states {
            *state = i64::from(cursor.little()?);
        }
        let mut out = Vec::new();
        out.try_reserve_exact(size as usize)
            .map_err(|e| io::Error::new(ErrorKind::OutOfMemory, e))?;
        out.resize(size as usize, 0);
        match order {
            RANSOrder::ZERO => {
                let (groups, tail) = out.as_chunks_mut::<4>();
                for group in groups {
                    for (c, state) in group.iter_mut().zip(&mut states) {
                        *c = self.advance(0, state, &mut cursor, written)?;
                    }
                }
                // The final one to three symbols need only the lookup.
                for (c, state) in tail.iter_mut().zip(states) {
                    *c = self.lookup(0, state, written)?;
                }
            }
            RANSOrder::ONE => {
                let quarter = out.len() / 4;
                let mut contexts = [0; 4];
                for offset in 0..quarter {
                    for lane in 0..4 {
                        let c =
                            self.advance(contexts[lane], &mut states[lane], &mut cursor, written)?;
                        out[lane * quarter + offset] = c;
                        contexts[lane] = c as usize;
                    }
                }
                for c in &mut out[4 * quarter..] {
                    *c = self.advance(contexts[3], &mut states[3], &mut cursor, written)?;
                    contexts[3] = *c as usize;
                }
            }
        }
        Ok(out)
    }
    #[inline]
    fn lookup(
        &self,
        context: usize,
        state: i64,
        written: Option<&[usize; SIZE]>,
    ) -> io::Result<u8> {
        let index = Utils::RANSGetCumulativeFrequency(state, SHIFT) as usize;
        if written.is_some_and(|prefix| index >= prefix[context]) {
            return Err(ErrorKind::Unsupported.into());
        }
        Ok(self.tables.lookup[context][index])
    }
    #[inline]
    fn advance(
        &self,
        context: usize,
        state: &mut i64,
        cursor: &mut Cursor<'_>,
        written: Option<&[usize; SIZE]>,
    ) -> io::Result<u8> {
        let c = self.lookup(context, *state, written)?;
        let next = self.tables.symbols[context][c as usize].advanceSymbolStep(*state, SHIFT);
        *state = Utils::RANSDecodeRenormalize4x8(next, cursor.input, &mut cursor.pos)
            .map_err(|e| io::Error::new(ErrorKind::UnexpectedEof, e))?;
        Ok(c)
    }
}
impl RANSDecode for RANS4x8Decode {
    fn uncompress(&mut self, input: &[u8]) -> io::Result<Vec<u8>> {
        self.uncompress(input)
    }
}

fn bounds(index: usize, size: usize, kind: ErrorKind) -> io::Error {
    thrown::array_index(
        kind,
        format!("Index {index} out of bounds for length {size}"),
    )
}
struct Cursor<'a> {
    input: &'a [u8],
    pos: i32,
}
impl Cursor<'_> {
    fn byte(&mut self) -> io::Result<usize> {
        let pos = self.pos as usize;
        let b = self
            .input
            .get(pos)
            .ok_or_else(|| bounds(pos, self.input.len(), ErrorKind::UnexpectedEof))?;
        self.pos += 1;
        Ok(*b as usize)
    }
    fn little(&mut self) -> io::Result<i32> {
        let mut bytes = [0; 4];
        for b in &mut bytes {
            *b = self.byte()? as u8;
        }
        Ok(i32::from_le_bytes(bytes))
    }
    fn next_symbol(&mut self, current: usize, remaining: &mut usize) -> io::Result<usize> {
        if *remaining != 0 {
            *remaining -= 1;
            return Ok(current + 1);
        }
        let next = self.byte()?;
        if current + 1 == next {
            *remaining = self.byte()?;
        }
        Ok(next)
    }
    fn row(
        &mut self,
        tables: &mut DecodingTables,
        context: usize,
        order_one: bool,
    ) -> io::Result<()> {
        if context >= SIZE {
            return Err(bounds(context, SIZE, ErrorKind::InvalidData));
        }
        tables.markRowUsed(context);
        let (mut remaining, mut start) = (0, 0);
        // Zero is a valid first symbol. Only subsequent zeros terminate a run.
        let mut symbol = self.byte()?;
        loop {
            let mut freq = self.byte()?;
            if symbol >= SIZE {
                return Err(bounds(symbol, SIZE, ErrorKind::InvalidData));
            }
            if freq >= 128 {
                freq = ((freq & 127) << 8) | self.byte()?;
            }
            if order_one && freq == 0 {
                freq = TOTAL;
            }
            tables.frequencies[context][symbol] = freq as i32;
            tables.symbols[context][symbol].set(start as i32, freq as i32);
            let end = start + freq;
            if end > TOTAL {
                return Err(thrown::array_index(
                    ErrorKind::InvalidData,
                    format!("Array index out of range: {end}"),
                ));
            }
            tables.lookup[context][start..end].fill(symbol as u8);
            start = end;
            symbol = self.next_symbol(symbol, &mut remaining)?;
            if symbol == 0 {
                break;
            }
        }
        if let Some(written) = &mut tables.written {
            written[context] = written[context].max(start);
        }
        Ok(())
    }
}
