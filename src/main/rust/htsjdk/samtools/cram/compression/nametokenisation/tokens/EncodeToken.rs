//! A fragment stored with the original name value and its relative coding.
//! Materializing a numeric token's string also changes its Java hash code.
#![allow(non_snake_case)]
use super::super::TokenStreams as T;
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::{beta::plugin::HtsVersion, samtools::cram::CRAMException};
use std::{
    cell::OnceCell,
    io::{self, ErrorKind},
    ops::Deref,
};

#[derive(Clone, Copy, Debug)]
enum Kind {
    Value,
    End,
    Distance,
}

#[derive(Clone, Debug)]
pub struct EncodeToken {
    token_type: u8,
    actual: Option<String>,
    relative: OnceCell<String>,
    number: OnceCell<i32>,
    kind: Kind,
}
impl EncodeToken {
    pub fn new(token_type: u8, actual: Option<&str>, relative: Option<&str>) -> Self {
        Self {
            token_type,
            actual: actual.map(str::to_owned),
            relative: relative.map_or_else(OnceCell::new, |s| OnceCell::from(s.to_owned())),
            number: OnceCell::new(),
            kind: Kind::Value,
        }
    }
    pub fn withRelativeInt(token_type: u8, actual: Option<&str>, number: i32) -> Self {
        Self {
            number: OnceCell::from(number),
            ..Self::new(token_type, actual, None)
        }
    }
    pub fn getRelativeValueAsInt(&self) -> io::Result<i32> {
        if let Some(&number) = self.number.get() {
            return Ok(number);
        }
        let value = self
            .relative
            .get()
            .ok_or_else(|| thrown::number(ErrorKind::InvalidInput, "Cannot parse null string"))?;
        let number = HtsVersion::parseInt(value).ok_or_else(|| {
            thrown::number(
                ErrorKind::InvalidInput,
                format!("For input string: \"{value}\""),
            )
        })?;
        Ok(*self.number.get_or_init(|| number))
    }
    pub const fn getTokenType(&self) -> u8 {
        self.token_type
    }
    pub fn getActualValue(&self) -> Result<Option<&str>, CRAMException> {
        match self.kind {
            Kind::End => Err(CRAMException::withMessage(
                "END tokens have no actual value properties",
            )),
            Kind::Distance => Err(CRAMException::withMessage(
                "DUP and DIFF tokens have no actual value properties",
            )),
            Kind::Value => Ok(self.actual.as_deref()),
        }
    }
    pub fn getRelativeValue(&self) -> Result<Option<&str>, CRAMException> {
        if matches!(self.kind, Kind::End) {
            return Err(CRAMException::withMessage(
                "END tokens have no relative value properties",
            ));
        }
        if let Some(&value) = self.number.get() {
            self.relative.get_or_init(|| value.to_string());
        }
        Ok(self.relative.get().map(String::as_str))
    }
    pub fn hashCode(&self) -> i32 {
        fn hash(text: Option<&String>) -> i32 {
            text.map_or(0, |s| {
                s.encode_utf16()
                    .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)))
            })
        }
        [
            i32::from(self.token_type as i8),
            hash(self.actual.as_ref()),
            hash(self.relative.get()),
        ]
        .into_iter()
        .fold(1i32, |h, v| h.wrapping_mul(31).wrapping_add(v))
    }
}

#[derive(Clone, Debug)]
pub struct EndToken(EncodeToken);
impl EndToken {
    pub fn new() -> Self {
        Self(EncodeToken {
            kind: Kind::End,
            ..EncodeToken::new(T::TOKEN_END, None, None)
        })
    }
}
impl Default for EndToken {
    fn default() -> Self {
        Self::new()
    }
}
impl Deref for EndToken {
    type Target = EncodeToken;
    fn deref(&self) -> &EncodeToken {
        &self.0
    }
}
impl From<EndToken> for EncodeToken {
    fn from(value: EndToken) -> Self {
        value.0
    }
}

#[derive(Clone, Debug)]
pub struct DupOrDiffToken(EncodeToken);
impl DupOrDiffToken {
    pub fn new(token_type: u8, relative: Option<&str>) -> Result<Self, CRAMException> {
        if !matches!(token_type, T::TOKEN_DUP | T::TOKEN_DIFF) {
            return Err(CRAMException::withMessage(
                "This constructor should only be used for token types TOKEN_DIFF and TOKEN_DUP",
            ));
        }
        Ok(Self(EncodeToken {
            kind: Kind::Distance,
            ..EncodeToken::new(token_type, None, relative)
        }))
    }
}
impl Deref for DupOrDiffToken {
    type Target = EncodeToken;
    fn deref(&self) -> &EncodeToken {
        &self.0
    }
}
impl From<DupOrDiffToken> for EncodeToken {
    fn from(value: DupOrDiffToken) -> Self {
        value.0
    }
}
