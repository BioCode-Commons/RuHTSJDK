/*
 * Copyright (c) 2012 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! BCF type descriptors, dictionaries and field conversions.
#![allow(non_snake_case)]
use super::BCF2Type as Type;
use crate::htsjdk::{
    samtools::util::FileExtensions,
    tribble::TribbleException,
    variant::{
        variantcontext::VariantAttribute as Value,
        vcf::{VCFConstants, VCFHeader},
    },
};
use std::{
    collections::HashSet,
    fmt, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BCF2Error {
    class: &'static str,
    message: Option<String>,
}
use BCF2Error as Error;
impl Error {
    pub(crate) fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: Some(message.into()),
        }
    }
    pub(crate) fn argument(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalArgumentException", message)
    }
    pub(crate) fn null(message: impl Into<String>) -> Self {
        Self::new("java.lang.NullPointerException", message)
    }
    pub(crate) fn tribble(message: impl Into<String>) -> Self {
        TribbleException::new(message).into()
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.className()))
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::new("java.io.IOException", e.to_string())
    }
}
impl From<TribbleException> for Error {
    fn from(e: TribbleException) -> Self {
        Self {
            class: e.getClassName(),
            message: e.getMessageOption(),
        }
    }
}
pub struct BCF2Utils;
impl BCF2Utils {
    pub const MAX_ALLELES_IN_GENOTYPES: i32 = 127;
    pub const OVERFLOW_ELEMENT_MARKER: i32 = 15;
    pub const MAX_INLINE_ELEMENTS: i32 = 14;
    pub const INTEGER_TYPES_BY_SIZE: [Type; 3] = [Type::INT8, Type::INT16, Type::INT32];
    pub const ID_TO_ENUM: [Option<Type>; 8] = [
        Some(Type::MISSING),
        Some(Type::INT8),
        Some(Type::INT16),
        Some(Type::INT32),
        None,
        Some(Type::FLOAT),
        None,
        Some(Type::CHAR),
    ];
    pub fn makeDictionary(header: &VCFHeader) -> Vec<String> {
        let mut dict = vec![VCFConstants::PASSES_FILTERS_v4.to_owned()];
        let mut seen = HashSet::from([dict[0].clone()]);
        for line in header.getMetaDataInInputOrder() {
            if line.shouldBeAddedToDictionary() {
                if let Some(id) = line.getID() {
                    if seen.insert(id.to_owned()) {
                        dict.push(id.to_owned());
                    }
                }
            }
        }
        dict
    }
    pub const fn encodeTypeDescriptor(nElements: i32, ty: Type) -> u8 {
        (((nElements & 15) << 4) | (ty.getID() & 15)) as u8
    }
    pub const fn decodeSize(descriptor: u8) -> i32 {
        (descriptor >> 4) as i32
    }
    pub const fn decodeTypeID(descriptor: u8) -> i32 {
        (descriptor & 15) as i32
    }
    /// Unassigned IDs 4 and 6 map to null. IDs beyond the lookup array
    /// throw a distinct bounds error in the upstream implementation.
    pub fn decodeType(descriptor: u8) -> Result<Option<Type>, Error> {
        let i = Self::decodeTypeID(descriptor) as usize;
        Self::ID_TO_ENUM.get(i).copied().ok_or_else(|| {
            Error::new(
                "java.lang.ArrayIndexOutOfBoundsException",
                format!("Index {i} out of bounds for length 8"),
            )
        })
    }
    pub const fn sizeIsOverflow(descriptor: u8) -> bool {
        Self::decodeSize(descriptor) == Self::OVERFLOW_ELEMENT_MARKER
    }
    /// A byte read through InputStream.read() narrows EOF to 0xff.
    pub fn readByte(stream: &mut (impl Read + ?Sized)) -> io::Result<i8> {
        let mut b = [0];
        Ok(if stream.read(&mut b)? == 0 {
            -1
        } else {
            b[0] as i8
        })
    }
    pub fn collapseStringList(strings: &[impl AsRef<str>]) -> String {
        if let [single] = strings {
            return single.as_ref().to_owned();
        }
        let mut out = String::new();
        for item in strings {
            out.push(',');
            out.push_str(item.as_ref());
        }
        out
    }
    pub fn collapseNullableStringList(strings: &[Option<&str>]) -> Option<String> {
        if let [single] = strings {
            return (*single).map(str::to_owned);
        }
        let mut out = String::new();
        for item in strings.iter().flatten() {
            out.push(',');
            out.push_str(item);
        }
        Some(out)
    }
    pub fn explodeStringList(collapsed: &str) -> Result<Vec<String>, Error> {
        let mut chars = collapsed.chars();
        chars.next().ok_or_else(|| {
            Error::new(
                "java.lang.StringIndexOutOfBoundsException",
                "begin 1, end 0, length 0",
            )
        })?;
        let data = chars.as_str();
        let text = data.trim_end_matches(',');
        if !data.is_empty() && text.is_empty() {
            return Ok(vec![]);
        }
        Ok(text.split(',').map(str::to_owned).collect())
    }
    pub fn isCollapsedString(s: &str) -> bool {
        s.starts_with(',')
    }
    /// Probe a new sidecar using exclusive creation. Never truncate an
    /// existing path to decide whether a shadow file could be created.
    pub fn shadowBCF(vcfFile: impl AsRef<Path>) -> Option<PathBuf> {
        let path = crate::htsjdk::samtools::util::IOUtil::absolutePath(vcfFile).ok()?;
        let value = path.to_str()?;
        if value.contains(FileExtensions::VCF) {
            return Some(
                value
                    .replace(FileExtensions::VCF, FileExtensions::BCF)
                    .into(),
            );
        }
        let bcf = PathBuf::from(format!("{value}{}", FileExtensions::BCF));
        if fs::File::open(&bcf).is_ok() {
            return Some(bcf);
        }
        let file = fs::File::create_new(&bcf).ok()?;
        drop(file);
        fs::remove_file(&bcf).ok()?;
        Some(bcf)
    }
    pub fn determineIntegerType(value: i32) -> Result<Type, Error> {
        Self::INTEGER_TYPES_BY_SIZE
            .into_iter()
            .find(|t| t.withinRange(i64::from(value)))
            .ok_or_else(|| {
                Error::tribble(format!(
                    "Integer cannot be encoded in allowable range of even INT32: {value}"
                ))
            })
    }
    pub fn determineIntegerTypeArray(values: &[i32]) -> Result<Type, Error> {
        let (lo, hi) = values
            .iter()
            .fold((0, 0), |(lo, hi), &n| (lo.min(n), hi.max(n)));
        Ok(Self::determineIntegerType(hi)?.max(Self::determineIntegerType(lo)?))
    }
    pub fn maxIntegerType(t1: Type, t2: Type) -> Result<Type, Error> {
        match t1 {
            Type::INT8 => Ok(t2),
            Type::INT16 if t2 == Type::INT32 => Ok(t2),
            Type::INT16 | Type::INT32 => Ok(t1),
            _ => Err(Error::tribble(format!("BUG: unexpected BCF2Type {t1}"))),
        }
    }
    /// The List overload returns immediately on an INT32, unlike int[].
    pub fn determineIntegerTypeList(values: &[i32]) -> Result<Type, Error> {
        let mut ty = Type::INT8;
        for &value in values {
            ty = ty.max(Self::determineIntegerType(value)?);
            if ty == Type::INT32 {
                break;
            }
        }
        Ok(ty)
    }
    pub fn toList(value: &Value) -> Vec<Value> {
        match value {
            Value::Null => Vec::new(),
            Value::List(v) => v.clone(),
            Value::Alleles(v) => v.iter().cloned().map(Value::Allele).collect(),
            Value::Integers(v) => v.iter().copied().map(Value::Integer).collect(),
            Value::Doubles(v) => v.iter().copied().map(Value::Double).collect(),
            _ => vec![value.clone()],
        }
    }
    pub fn headerLinesAreOrderedConsistently(
        outputHeader: &VCFHeader,
        genotypesBlockHeader: &VCFHeader,
    ) -> bool {
        if outputHeader.getSampleNamesInOrder().unwrap_or_default()
            != genotypesBlockHeader
                .getSampleNamesInOrder()
                .unwrap_or_default()
        {
            return false;
        }
        let output = outputHeader.getMetaDataInInputOrder();
        let mut targets = output.iter().filter(|line| line.getID().is_some());
        genotypesBlockHeader
            .getMetaDataInInputOrder()
            .iter()
            .filter(|line| line.getID().is_some())
            .all(|source| {
                targets.next().is_some_and(|target| {
                    std::mem::discriminant(source) == std::mem::discriminant(target)
                        && source.getID() == target.getID()
                })
            })
    }
}
