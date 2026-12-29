//! Adaptive interleaved frequency/symbol pairs. The same update rule is
//! used after both encoding and decoding a symbol.
#![allow(non_snake_case)]
use super::{Constants, RangeCoder};
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind};

#[derive(Clone, Debug)]
pub struct ByteModel {
    pub totalFrequency: i32,
    pub maxSymbol: i32,
    pub data: Box<[i32]>,
}

impl ByteModel {
    pub fn new(num_symbols: i32) -> io::Result<Self> {
        let n = num_symbols.wrapping_mul(2);
        if n < 0 {
            return Err(thrown::negative_size(
                ErrorKind::InvalidInput,
                n.to_string(),
            ));
        }
        let mut data = Vec::new();
        data.try_reserve_exact(n as usize)
            .map_err(io::Error::other)?;
        data.resize(n as usize, 0);
        let mut model = Self {
            totalFrequency: num_symbols,
            maxSymbol: num_symbols.wrapping_sub(1),
            data: data.into_boxed_slice(),
        };
        model.reset();
        Ok(model)
    }
    pub fn reset(&mut self) {
        self.totalFrequency = self.maxSymbol.wrapping_add(1);
        for (i, pair) in self.data.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            pair[0] = 1;
            pair[1] = i as i32;
        }
    }
    pub fn modelRenormalize(&mut self) {
        self.totalFrequency = 0;
        for pair in self.data.as_chunks_mut::<2>().0 {
            pair[0] = pair[0].wrapping_sub(pair[0] >> 1);
            self.totalFrequency = self.totalFrequency.wrapping_add(pair[0]);
        }
    }
    #[inline]
    fn update(&mut self, index: usize) {
        self.data[index] = self.data[index].wrapping_add(Constants::STEP);
        self.totalFrequency = self.totalFrequency.wrapping_add(Constants::STEP);
        if self.totalFrequency > Constants::MAX_FREQ {
            self.modelRenormalize();
        }
        if index > 0 && self.data[index] > self.data[index - 2] {
            self.data.swap(index, index - 2);
            self.data.swap(index + 1, index - 1);
        }
    }
    fn invalid_index(&self, index: usize) -> io::Error {
        thrown::array_index(
            ErrorKind::InvalidData,
            format!("Index {index} out of bounds for length {}", self.data.len()),
        )
    }
    #[inline]
    pub fn modelEncode(&mut self, coder: &mut RangeCoder<'_>, symbol: i32) -> io::Result<()> {
        let mut cumulative = 0i32;
        for (i, pair) in self.data.as_chunks::<2>().0.iter().enumerate() {
            if pair[1] == symbol {
                coder.rangeEncode(cumulative, pair[0], self.totalFrequency)?;
                self.update(i * 2);
                return Ok(());
            }
            cumulative = cumulative.wrapping_add(pair[0]);
        }
        Err(self.invalid_index(self.data.len() + 1))
    }
    #[inline]
    pub fn modelDecode(
        &mut self,
        input: &mut &[u8],
        coder: &mut RangeCoder<'_>,
    ) -> io::Result<i32> {
        let freq = coder.rangeGetFrequency(self.totalFrequency)?;
        let mut cumulative = 0i32;
        for (i, pair) in self.data.as_chunks::<2>().0.iter().enumerate() {
            let next = cumulative.wrapping_add(pair[0]);
            if next > freq {
                coder.rangeDecode(input, cumulative, pair[0])?;
                let symbol = pair[1];
                self.update(i * 2);
                return Ok(symbol);
            }
            cumulative = next;
        }
        Err(self.invalid_index(self.data.len()))
    }
}
