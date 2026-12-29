/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Build or reuse a Tribble index and count all features from the source.
#![allow(non_snake_case)]

use crate::htsjdk::{
    samtools::util::RuntimeIOException,
    tribble::{
        bed::BEDCodec,
        index::{FactoryCodec, Index, IndexFactory, LoadedIndex},
        AbstractFeatureReader, FeatureReader, Tribble,
    },
};
use std::{
    fs::File,
    io::{self, Write},
    path::Path,
};

pub struct CountRecords;
impl CountRecords {
    /// The command entry point returns a status in place of System.exit.
    pub fn main(args: &[String]) -> io::Result<i32> {
        if args.len() > 2 {
            return Ok(Self::printUsage());
        }
        let input = args.first().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Index 0 out of bounds for length 0",
            )
        })?;
        if !Path::new(input).exists() {
            crate::err_println!(
                "File {} doesnt' exist",
                crate::htsjdk::samtools::util::IOUtil::displayPath(input).display()
            );
            return Ok(Self::printUsage());
        }
        let threshold = match args.get(1) {
            None => -1,
            Some(s) => s.parse().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("For input string: \"{s}\""),
                )
            })?,
        };
        Self::runWithIndex(input, Self::getFeatureCodec(input)?, threshold)?;
        Ok(0)
    }

    pub fn printUsage() -> i32 {
        crate::err_println!("Usage: java -jar CountRecords.jar <inputFile>");
        crate::err_println!("    Where input can be of type: VCF (ends in .vcf or .VCF");
        crate::err_println!("                                Bed (ends in .bed or .bed");
        1
    }

    pub fn runWithIndex(
        input: impl AsRef<Path>,
        codec: impl FactoryCodec,
        threshold: i32,
    ) -> io::Result<i64> {
        Self::runWithIndexTo(input, codec, threshold, crate::system_err::SystemErr)
    }

    pub fn runWithIndexTo(
        input: impl AsRef<Path>,
        mut codec: impl FactoryCodec,
        threshold: i32,
        mut err: impl Write,
    ) -> io::Result<i64> {
        let input = input.as_ref();
        let index = Self::loadIndexTo(input, &mut codec, &mut err)?;
        if threshold != -1 {
            let LoadedIndex::Linear(linear) = &index else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Expected LinearIndex",
                ));
            };
            // The command intentionally ignores the separately optimized copy.
            linear.optimizeWithThreshold(f64::from(threshold))?;
        }
        let count = (|| -> io::Result<i64> {
            let path = crate::htsjdk::samtools::util::IOUtil::absolutePath(input)?;
            let mut reader = AbstractFeatureReader::getFeatureReaderWithIndex(
                &path.to_string_lossy(),
                codec,
                index,
            )?;
            let mut total = 0;
            for record in reader.iterator()? {
                record?;
                total += 1;
            }
            Ok(total)
        })()
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                RuntimeIOException::withMessageAndCause(
                    format!(
                        "Something went wrong while reading feature file {}",
                        input.display()
                    ),
                    e,
                ),
            )
        })?;
        writeln!(err, "We saw {count} record in file {}", input.display())?;
        Ok(count)
    }

    pub fn loadIndex(
        input: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
    ) -> io::Result<LoadedIndex> {
        Self::loadIndexTo(input, codec, crate::system_err::SystemErr)
    }

    pub fn loadIndexTo(
        input: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
        mut err: impl Write,
    ) -> io::Result<LoadedIndex> {
        let input = input.as_ref();
        let dest = Tribble::indexFileForFile(input)?;
        if File::open(&dest).is_ok() {
            writeln!(
                err,
                "Loading index from disk for index file -> {}",
                dest.display()
            )?;
            IndexFactory::loadIndex(&dest.to_string_lossy())
        } else {
            writeln!(
                err,
                "Creating the index and memory, then writing to disk for index file -> {}",
                dest.display()
            )?;
            Self::createAndWriteNewIndex(input, dest, codec)
        }
    }

    pub fn createAndWriteNewIndex(
        input: impl AsRef<Path>,
        index_file: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
    ) -> io::Result<LoadedIndex> {
        let path = input.as_ref();
        IndexFactory::createLinearIndex(path, codec)
            .and_then(|linear| {
                linear.writePath(index_file)?;
                Ok(LoadedIndex::Linear(linear))
            })
            .map_err(|e| {
                io::Error::new(
                    e.kind(),
                    RuntimeIOException::withMessageAndCause(
                        format!("Unable to create index from file {}", path.display()),
                        e,
                    ),
                )
            })
    }

    /// The original example recognizes only the two case-sensitive BED suffixes.
    pub fn getFeatureCodec(input: impl AsRef<Path>) -> io::Result<BEDCodec> {
        let path = input.as_ref();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.ends_with(".bed") || name.ends_with(".BED"))
        {
            Ok(BEDCodec::new())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Unable to determine correct file type based on the file name, for file -> {}",
                    path.display()
                ),
            ))
        }
    }
}
