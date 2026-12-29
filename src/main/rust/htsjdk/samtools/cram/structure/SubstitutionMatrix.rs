/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY ErrorKind::InvalidData, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! Packed CRAM substitution vectors and their two lookup directions.
//! A serialized matrix and one built from feature counts differ for the
//! lowercase reference symbol 'n'. The serializer retains trailing bytes.
#![allow(non_snake_case)]
use super::SubstitutionBase as Base;
use crate::htsjdk::samtools::cram::{encoding::readfeatures::Substitution, thrown};
use java_behavior::object_sort::sort_by;
use std::{
    convert::Infallible,
    fmt,
    io::{self, ErrorKind},
};

const N: usize = Base::values().len();
const CODES: usize = N - 1;

#[derive(Clone, Debug)]
pub struct SubstitutionMatrix {
    encoded: Vec<u8>,
    codes: [[i8; N]; N],
    bases: [[i8; CODES]; N],
    lower_n: bool,
}

fn java_char(value: i8) -> char {
    // Sign extension of an i8 never produces a surrogate code unit.
    char::from_u32(u32::from(value as u16)).unwrap()
}

impl SubstitutionMatrix {
    pub const BASES_SIZE: i32 = N as i32;
    pub const SYMBOL_SPACE_SIZE: i32 = 128;

    /// Decode the first five bytes. When a malformed row repeats a code,
    /// the last symbol assigned to that code wins.
    pub fn new(matrix: impl Into<Vec<u8>>) -> io::Result<Self> {
        let encoded = matrix.into();
        if encoded.len() < N {
            let n = encoded.len();
            return Err(thrown::array_index(
                ErrorKind::InvalidData,
                format!("Index {n} out of bounds for length {n}"),
            ));
        }
        Ok(Self::unpack(encoded, false))
    }
    fn unpack(encoded: Vec<u8>, lower_n: bool) -> Self {
        let mut bases = [[0; CODES]; N];
        let mut codes = [[0; N]; N];
        for (row, &packed) in encoded[..N].iter().enumerate() {
            let mut shift = 6;
            for (column, symbol) in Base::values().iter().enumerate() {
                if column == row {
                    continue;
                }
                let code = (packed >> shift) & 3;
                bases[row][code as usize] = symbol.getBase();
                shift -= 2;
            }
            for (code, &base) in bases[row].iter().enumerate() {
                if let Some(column) = Base::index_of(base) {
                    codes[row][column] = code as i8;
                }
            }
        }
        Self {
            encoded,
            bases,
            codes,
            lower_n,
        }
    }
    /// Construct from the substitution features projected out of CRAM
    /// records. Positions and any previously assigned codes are ignored.
    pub fn fromSubstitutions<'a>(
        features: impl IntoIterator<Item = &'a Substitution>,
    ) -> io::Result<Self> {
        Self::fromPairs(
            features
                .into_iter()
                .map(|s| (s.getReferenceBase(), s.getBase())),
        )
    }
    /// Each item is (reference byte, read byte), in that order.
    pub fn fromPairs(pairs: impl IntoIterator<Item = (i8, i8)>) -> io::Result<Self> {
        let mut counts = [[0i64; N]; N];
        for (reference, read) in pairs {
            if reference <= 0 || read <= 0 {
                return Err(thrown::argument(ErrorKind::InvalidData, format!("CRAM: Attempt to generate a substitution code for invalid reference base with value '{reference}'")));
            }
            // Only the five uppercase rows and columns of the original
            // 128-by-128 count table are consulted during packing.
            if let (Some(r), Some(b)) = (Base::index_of(reference), Base::index_of(read)) {
                counts[r][b] = counts[r][b].wrapping_add(1);
            }
        }
        Ok(Self::fromCounts(&counts))
    }
    /// Rows and columns follow SubstitutionBase declaration order. The
    /// diagonal is omitted from the packed vector for each row.
    pub fn fromCounts(counts: &[[i64; N]; N]) -> Self {
        let mut packed = Vec::with_capacity(N);
        for (row, frequencies) in counts.iter().enumerate() {
            let mut order = std::array::from_fn::<_, CODES, _>(|i| if i < row { i } else { i + 1 });
            rank(&mut order, frequencies);
            let mut ranks = [0u8; N];
            for (code, &column) in order.iter().enumerate() {
                ranks[column] = code as u8;
            }
            let mut vector = 0u8;
            for (column, code) in ranks.into_iter().enumerate() {
                if column != row {
                    vector = (vector << 2) | code;
                }
            }
            packed.push(vector);
        }
        Self::unpack(packed, true)
    }
    pub fn code(&self, reference: i8, read: i8) -> io::Result<i8> {
        if reference <= 0 || (reference as u8).is_ascii_lowercase() {
            return Err(thrown::argument(ErrorKind::InvalidData, format!("CRAM: Attempt to generate a substitution code for invalid or lower case reference base '{}'",java_char(reference))));
        }
        if read <= 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidData,
                format!(
                "CRAM: Attempt to generate a substitution code for an invalid read base value '{}'",
                java_char(read)
            ),
            ));
        }
        Ok(match (Base::index_of(reference), Base::index_of(read)) {
            (Some(r), Some(b)) => self.codes[r][b],
            _ => 0,
        })
    }
    fn row(&self, reference: i8) -> [i8; CODES] {
        if reference == b'n' as i8 && !self.lower_n {
            return [0; CODES];
        }
        Base::index_of((reference as u8).to_ascii_uppercase() as i8)
            .map_or([0; CODES], |r| self.bases[r])
    }
    pub fn base(&self, reference: i8, code: i8) -> io::Result<i8> {
        if reference <= 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidData,
                format!(
                    "CRAM: Attempt to generate a substitution code for invalid reference base '{}'",
                    java_char(reference)
                ),
            ));
        }
        if code < 0 {
            return Err(thrown::array_index(
                ErrorKind::InvalidData,
                format!(
                    "Index {code} out of bounds for length {}",
                    Self::SYMBOL_SPACE_SIZE
                ),
            ));
        }
        let base = self.row(reference).get(code as usize).copied().unwrap_or(0);
        if base == 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidData,
                format!(
                    "CRAM: Attempt to retrieve a substitution base for invalid base '{}'",
                    java_char(reference)
                ),
            ));
        }
        Ok(base)
    }
    pub fn getEncodedMatrix(&self) -> &[u8] {
        &self.encoded
    }
    /// As in HTSJDK, changing the serialized bytes leaves the expanded
    /// lookups unchanged. Construct a new matrix to unpack them again.
    pub fn getEncodedMatrixMut(&mut self) -> &mut [u8] {
        &mut self.encoded
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for SubstitutionMatrix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for lower in [false, true] {
            for &symbol in Base::values() {
                let b = symbol.getBase() as u8;
                let reference = if lower { b.to_ascii_lowercase() } else { b };
                write!(f, "{}:", char::from(reference))?;
                for base in self.row(reference as i8) {
                    write!(f, "{}", java_char(base))?;
                }
                f.write_str("\t")?;
            }
        }
        Ok(())
    }
}

// The comparator narrows the subtraction of two counts to int, so differences outside of its
// range can contradict each other.
fn rank(order: &mut [usize; CODES], counts: &[i64; N]) {
    let compare = |&a: &usize, &b: &usize| -> Result<i32, Infallible> {
        Ok(if counts[a] == counts[b] {
            a as i32 - b as i32
        } else {
            counts[b].wrapping_sub(counts[a]) as i32
        })
    };
    sort_by(order, compare).expect("a sort of four elements merges no runs");
}
