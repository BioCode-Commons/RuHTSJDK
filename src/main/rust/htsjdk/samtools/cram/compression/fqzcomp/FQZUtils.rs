//! FQZComp's two-level run-length lookup table decoding.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind};

#[derive(Clone, Copy, Debug, Default)]
pub struct FQZUtils;

impl FQZUtils {
    pub const fn new() -> Self {
        Self
    }
    pub(super) fn byte(input: &mut &[u8]) -> io::Result<i32> {
        let (&b, tail) = input
            .split_first()
            .ok_or_else(|| thrown::underflow(ErrorKind::UnexpectedEof))?;
        *input = tail;
        Ok(i32::from(b))
    }
    pub(super) fn bounds(index: i32, length: usize) -> io::Error {
        thrown::array_index(
            ErrorKind::InvalidInput,
            format!("Index {index} out of bounds for length {length}"),
        )
    }
    pub fn readArray(input: &mut &[u8], table: &mut [i32], size: i32) -> io::Result<()> {
        let mut runs = [0i32; 1024];
        let mut count = 0;
        let mut last = -1;
        let mut total = 0;
        while total < size {
            let run = Self::byte(input)?;
            let append = |index: usize| Self::bounds(index as i32, 1024);
            *runs.get_mut(count).ok_or_else(|| append(count))? = run;
            count += 1;
            total += run;
            if run == last {
                let repeat = Self::byte(input)?;
                total += run * repeat;
                for _ in 0..repeat {
                    *runs.get_mut(count).ok_or_else(|| append(count))? = run;
                    count += 1;
                }
            }
            last = run;
        }
        let mut index = 0;
        let mut value = 0;
        let mut filled = 0;
        let capacity = table.len();
        while filled < size {
            let mut length = 0;
            loop {
                let part = *runs
                    .get(index)
                    .ok_or_else(|| Self::bounds(index as i32, runs.len()))?;
                index += 1;
                length += part;
                if part != 255 {
                    break;
                }
            }
            // Match the Java inner loop even when a run exceeds size.
            for _ in 0..length {
                *table
                    .get_mut(filled as usize)
                    .ok_or_else(|| Self::bounds(filled, capacity))? = value;
                filled += 1;
            }
            value += 1;
        }
        Ok(())
    }
}
