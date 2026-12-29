//! CRAM 3.1 Nx16 decoding. Raw frequency tables and run metadata share
//! the order-zero decoder with the framed stream.
#![allow(non_snake_case)]
use super::super::CompressionUtils as Bytes;
use super::rans_decode::DecodingTables;
use super::{Constants as C, RANSDecode, RANSNx16Params as Params, RANSOrder, Utils};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::cram::CRAMException;
use std::io::{self, ErrorKind};

const SIZE: usize = C::NUMBER_OF_SYMBOLS as usize;
const SHIFT: i32 = C::TOTAL_FREQ_SHIFT;

#[derive(Default)]
pub struct RANSNx16Decode {
    pub(crate) tables: DecodingTables,
}

impl RANSNx16Decode {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decode a framed stream. Sizes omitted under NOSZ are supplied by
    /// a parent stripe, or zero at the public entry point.
    // Equivalence: EQH-CRAM-AHEAD
    pub fn uncompress(&mut self, input: &[u8]) -> io::Result<Vec<u8>> {
        let mut source = Source::new(input)?;
        let mut stripes = Vec::<Stripe>::new();
        let mut size = 0;
        // Hold stripe frames explicitly to avoid growing the call stack
        // with nested striped inputs. All children share the parent's cursor.
        loop {
            let mut data = if source.done() {
                Vec::new()
            } else {
                let params = Params::new(i32::from(source.byte()?));
                if self.tables.written.is_some() && !stripes.is_empty() && !params.isNosz() {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                if !params.isNosz() {
                    size = source.uint()?;
                }
                if params.isStripe() {
                    let count = usize::from(source.byte()?);
                    // The compressed lengths do not bound child decoders.
                    for _ in 0..count {
                        source.uint()?;
                    }
                    self.check_size(size)?;
                    if self.tables.written.is_some() && !stripes.is_empty() {
                        return Err(io::ErrorKind::Unsupported.into());
                    }
                    if count > 0 {
                        let frame = Stripe {
                            size,
                            count,
                            children: Vec::with_capacity(count),
                        };
                        size = frame.child_size(0);
                        stripes.push(frame);
                        continue;
                    }
                    array(size)?
                } else {
                    self.decode(&mut source, params, size)?
                }
            };
            loop {
                let Some(parent) = stripes.last_mut() else {
                    return Ok(data);
                };
                parent.children.push(data);
                if parent.children.len() < parent.count {
                    size = parent.child_size(parent.children.len());
                    break;
                }
                data = parent.transpose()?;
                stripes.pop();
            }
        }
    }

    fn decode(
        &mut self,
        source: &mut Source<'_>,
        params: Params,
        mut size: i32,
    ) -> io::Result<Vec<u8>> {
        // Bound intermediate arrays as well as the final block during read-ahead.
        self.check_size(size)?;
        let lanes = params.getNumInterleavedRANSStates() as usize;
        let pack = if params.isPack() {
            let count = source.byte()?;
            if count == 0 || count > 16 {
                return Err(cram(format!("Bit Packing is not permitted when number of distinct symbols is greater than 16 or equal to 0. Number of distinct symbols: {count}")));
            }
            let mapping = source.take(i32::from(count))?;
            let length = size;
            size = source.uint()?;
            Some((mapping, length))
        } else {
            None
        };
        self.check_size(size)?;
        let runs = if params.isRLE() {
            let meta_size = source.uint()?;
            let length = size;
            size = source.uint()?;
            let bytes = if meta_size & 1 != 0 {
                source.take((meta_size - 1) / 2)?.to_vec()
            } else {
                let packed_len = source.uint()?;
                let packed = source.take(packed_len)?;
                self.raw(
                    &mut Source::new(packed)?,
                    meta_size / 2,
                    lanes,
                    RANSOrder::ZERO,
                )?
            };
            Some(Runs::new(bytes, length)?)
        } else {
            None
        };

        let mut out = if params.isCAT() {
            source.take(size)?.to_vec()
        } else {
            if size == 0 {
                return Err(cram("Unexpected uncompressed size of 0 in RANSNx16 stream"));
            }
            self.raw(source, size, lanes, params.getOrder())?
        };
        if let Some(runs) = runs {
            out = runs.expand(&out)?;
        }
        if let Some((mapping, len)) = pack {
            out = Bytes::decodePack(&out, mapping, mapping.len() as i32, len)?;
        }
        Ok(out)
    }

    fn check_size(&self, size: i32) -> io::Result<()> {
        if self.tables.written.is_some() && !(0..=2 * 1024 * 1024).contains(&size) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(())
    }

    fn raw(
        &mut self,
        source: &mut Source<'_>,
        size: i32,
        lanes: usize,
        order: RANSOrder,
    ) -> io::Result<Vec<u8>> {
        if size < 0 {
            return Err(negative(size));
        }
        self.check_size(size)?;
        let shift = match order {
            RANSOrder::ZERO => {
                self.read_table(source, order, SHIFT)?;
                SHIFT
            }
            RANSOrder::ONE => {
                let first = source.byte()?;
                let bits = i32::from(first >> 4);
                if first & 1 != 0 {
                    let size = source.uint()?;
                    let packed_len = source.uint()?;
                    let packed = source.take(packed_len)?;
                    let table = self.raw(&mut Source::new(packed)?, size, 4, RANSOrder::ZERO)?;
                    self.read_table(&mut Source::new(&table)?, order, bits)?;
                } else {
                    self.read_table(source, order, bits)?;
                }
                bits
            }
        };
        match self.tables.written.as_deref() {
            Some(prefix) => self.decode_states(source, size, lanes, order, shift, Some(prefix)),
            None => self.decode_states(source, size, lanes, order, shift, None),
        }
    }
    #[inline(always)]
    fn decode_states(
        &self,
        source: &mut Source<'_>,
        size: i32,
        lanes: usize,
        order: RANSOrder,
        shift: i32,
        written: Option<&[usize; SIZE]>,
    ) -> io::Result<Vec<u8>> {
        let mut states = [0; 32];
        let states = &mut states[..lanes];
        for state in states.iter_mut() {
            *state = source.little()?;
        }
        let mut out = array(size)?;
        match order {
            RANSOrder::ZERO => {
                // All states, including a partial final group, renormalize.
                for group in out.chunks_mut(lanes) {
                    for (c, state) in group.iter_mut().zip(states.iter_mut()) {
                        *c = self.advance(source, 0, state, shift, written)?;
                    }
                }
            }
            RANSOrder::ONE => {
                let mut context = [0; 32];
                let span = out.len() / lanes;
                for offset in 0..span {
                    for (lane, state) in states.iter_mut().enumerate() {
                        let c = self.advance(source, context[lane], state, shift, written)?;
                        out[lane * span + offset] = c;
                        context[lane] = c as usize;
                    }
                }
                let last = lanes - 1;
                for c in &mut out[span * lanes..] {
                    *c = self.advance(source, context[last], &mut states[last], shift, written)?;
                    context[last] = *c as usize;
                }
            }
        }
        Ok(out)
    }
    #[inline]
    // Equivalence: EQH-CRAM-AHEAD, EQH-CRAM-NX16
    fn advance(
        &self,
        source: &mut Source<'_>,
        context: usize,
        state: &mut i64,
        shift: i32,
        written: Option<&[usize; SIZE]>,
    ) -> io::Result<u8> {
        let index = Utils::RANSGetCumulativeFrequency(*state, shift) as usize;
        // A malformed stream can read a byte left by a preceding slice. Only
        // the ordered reader has that byte, so let it decode the slice itself.
        if written.is_some_and(|prefix| index >= prefix[context]) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let row = &self.tables.lookup[context];
        let c = *row.get(index).ok_or_else(|| bounds(index, row.len()))?;
        let next = self.tables.symbols[context][c as usize].advanceSymbolStep(*state, shift);
        // Look at the next word without consuming it. Only states below
        // the lower bound take the word. At the tail keep the bytewise
        // checks, including the exact error for a missing second byte.
        let pos = source.pos as usize;
        if let Some(pair) = source.input.get(pos..pos + 2) {
            let bits = i64::from(u16::from_le_bytes([pair[0], pair[1]]));
            let refill = next < i64::from(C::RANS_Nx16_LOWER_BOUND);
            *state = if refill { (next << 16) | bits } else { next };
            source.pos += 2 * i32::from(refill);
        } else {
            *state = Utils::RANSDecodeRenormalizeNx16(next, source.input, &mut source.pos)
                .map_err(|e| io::Error::new(ErrorKind::UnexpectedEof, e))?;
        }
        Ok(c)
    }
    fn read_table(
        &mut self,
        source: &mut Source<'_>,
        order: RANSOrder,
        shift: i32,
    ) -> io::Result<()> {
        // A compressed table can itself have used the order-zero tables.
        self.tables.resetDecoderState();
        let alphabet = source.alphabet()?;
        for (context, &present) in alphabet.iter().enumerate() {
            if order == RANSOrder::ZERO && context != 0 {
                break;
            }
            if order == RANSOrder::ONE && !present {
                continue;
            }
            self.tables.markRowUsed(context);
            let row = &mut self.tables.frequencies[context];
            let mut run = 0;
            for (n, &exists) in row.iter_mut().zip(&alphabet) {
                if !exists {
                    continue;
                }
                if run > 0 {
                    run -= 1;
                    continue;
                }
                *n = source.uint()?;
                if order == RANSOrder::ONE && *n == 0 {
                    run = source.byte()?;
                }
            }
            Utils::normaliseFrequenciesOrder0Shift(row, shift)?;
            let mut start = 0i32;
            for (i, &n) in row.iter().enumerate() {
                if order == RANSOrder::ZERO && !alphabet[i] {
                    continue;
                }
                self.tables.symbols[context][i].set(start, n);
                let end = start.wrapping_add(n);
                if end < start {
                    return Err(thrown::argument(
                        ErrorKind::InvalidInput,
                        format!("fromIndex({start}) > toIndex({end})"),
                    ));
                }
                if end > C::TOTAL_FREQ {
                    return Err(thrown::array_index(
                        ErrorKind::InvalidData,
                        format!("Array index out of range: {end}"),
                    ));
                }
                self.tables.lookup[context][start as usize..end as usize].fill(i as u8);
                start = end;
            }
            if let Some(written) = &mut self.tables.written {
                written[context] = written[context].max(start as usize);
            }
        }
        Ok(())
    }
}
impl RANSDecode for RANSNx16Decode {
    fn uncompress(&mut self, input: &[u8]) -> io::Result<Vec<u8>> {
        self.uncompress(input)
    }
}

fn cram(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, CRAMException::withMessage(message))
}
fn bounds(index: usize, len: usize) -> io::Error {
    thrown::array_index(
        ErrorKind::InvalidData,
        format!("Index {index} out of bounds for length {len}"),
    )
}
fn negative(size: i32) -> io::Error {
    thrown::negative_size(ErrorKind::InvalidInput, size.to_string())
}
fn array(size: i32) -> io::Result<Vec<u8>> {
    if size < 0 {
        return Err(negative(size));
    }
    Bytes::allocateByteBuffer(size)
}

struct Source<'a> {
    input: &'a [u8],
    pos: i32,
}
impl<'a> Source<'a> {
    fn new(input: &'a [u8]) -> io::Result<Self> {
        if input.len() > i32::MAX as usize {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Input exceeds Java array length",
            ));
        }
        Ok(Self { input, pos: 0 })
    }
    fn done(&self) -> bool {
        self.pos as usize >= self.input.len()
    }
    fn byte(&mut self) -> io::Result<u8> {
        let i = self.pos as usize;
        let value = *self
            .input
            .get(i)
            .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, bounds(i, self.input.len())))?;
        self.pos += 1;
        Ok(value)
    }
    fn uint(&mut self) -> io::Result<i32> {
        Bytes::readUint7Bytes(self.input, &mut self.pos)
            .map_err(|e| io::Error::new(ErrorKind::UnexpectedEof, e))
    }
    fn little(&mut self) -> io::Result<i64> {
        let mut bytes = [0; 4];
        for b in &mut bytes {
            *b = self.byte()?;
        }
        Ok(i64::from(u32::from_le_bytes(bytes)))
    }
    fn take(&mut self, n: i32) -> io::Result<&'a [u8]> {
        if n < 0 {
            return Err(negative(n));
        }
        let start = self.pos as usize;
        let end = start + n as usize;
        let data = self.input.get(start..end).ok_or_else(|| {
            thrown::array_index(
                ErrorKind::UnexpectedEof,
                format!(
                    "arraycopy: last source index {end} out of bounds for byte[{}]",
                    self.input.len()
                ),
            )
        })?;
        self.pos = end as i32;
        Ok(data)
    }
    fn alphabet(&mut self) -> io::Result<[bool; SIZE]> {
        let mut seen = [false; SIZE];
        let mut c = self.byte()? as usize;
        let mut run = 0;
        loop {
            *seen.get_mut(c).ok_or_else(|| bounds(c, SIZE))? = true;
            if run > 0 {
                run -= 1;
                c += 1;
            } else {
                let next = self.byte()? as usize;
                if next == c + 1 {
                    run = self.byte()?;
                }
                c = next;
            }
            if c == 0 {
                return Ok(seen);
            }
        }
    }
}

struct Runs {
    meta: Vec<u8>,
    pos: i32,
    symbols: [bool; SIZE],
    size: i32,
}
impl Runs {
    fn new(meta: Vec<u8>, size: i32) -> io::Result<Self> {
        let mut cursor = Source::new(&meta)?;
        let mut symbols = [false; SIZE];
        let count = match cursor.byte()? {
            0 => SIZE,
            n => n as usize,
        };
        for _ in 0..count {
            symbols[cursor.byte()? as usize] = true;
        }
        let pos = cursor.pos;
        Ok(Self {
            meta,
            pos,
            symbols,
            size,
        })
    }
    // Equivalence: EQH-CRAM-NX16
    fn expand(mut self, data: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = array(self.size)?;
        let mut i = 0;
        for &c in data {
            if i == out.len() {
                break;
            }
            if !self.symbols[c as usize] {
                out[i] = c;
                i += 1;
                continue;
            }
            let run = Bytes::readUint7Bytes(&self.meta, &mut self.pos)?;
            if run < 0 {
                continue;
            }
            let end = i + run as usize + 1;
            if end > out.len() {
                return Err(bounds(out.len(), out.len()));
            }
            out[i..end].fill(c);
            i = end;
        }
        if i < out.len() {
            return Err(bounds(data.len(), data.len()));
        }
        Ok(out)
    }
}

struct Stripe {
    size: i32,
    count: usize,
    children: Vec<Vec<u8>>,
}
impl Stripe {
    fn child_size(&self, i: usize) -> i32 {
        self.size / self.count as i32 + i32::from(self.size % self.count as i32 > i as i32)
    }
    fn transpose(&self) -> io::Result<Vec<u8>> {
        let mut out = array(self.size)?;
        for (lane, child) in self.children.iter().enumerate() {
            let needed = self.child_size(lane) as usize;
            if child.len() < needed {
                return Err(bounds(child.len(), child.len()));
            }
            for (i, &c) in child[..needed].iter().enumerate() {
                out[i * self.count + lane] = c;
            }
        }
        Ok(out)
    }
}
