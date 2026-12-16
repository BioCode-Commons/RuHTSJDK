/*
 * The MIT License
 *
 * Copyright (c) 2016 The Broad Institute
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
 */

//! Native entry point for the HTSJDK variant traversal and VCF copy example.
#![allow(non_snake_case)]
use crate::htsjdk::{
    samtools::{
        util::{Log, ProgressLogger},
        Defaults,
    },
    tribble::AbstractFeatureReader,
    variant::{
        variantcontext::writer::{Options, OutputType, VariantContextWriterBuilder},
        vcf::VCFCodec,
    },
};
use std::{env, io, time::Instant};

pub struct PrintVariantsExample;
impl PrintVariantsExample {
    /// Arguments exclude the executable. Return the exit status instead of
    /// terminating the caller when the input argument is missing.
    pub fn main(args: &[String]) -> io::Result<i32> {
        let Some(input) = args.first() else {
            println!("Usage: htsjdk.variant.example.PrintVariantsExample inFile [outFile]");
            return Ok(1);
        };
        let start = Instant::now();
        let log = Log::getInstance("htsjdk.variant.example.PrintVariantsExample");
        log.info([format!("Start with args:[{}]", args.join(", "))]);
        Self::printConfigurationInfo(&log);
        let mut writer = match args.get(1) {
            Some(output) => Some(
                VariantContextWriterBuilder::new()
                    .setOutputFile(output)?
                    .setOutputFileType(OutputType::VCF)?
                    .unsetOption(Options::INDEX_ON_THE_FLY)
                    .build()?,
            ),
            None => None,
        };
        let mut traverse = || -> io::Result<()> {
            let path = std::path::absolute(input)?;
            let mut reader = AbstractFeatureReader::getFeatureReaderWithRequirement(
                &path.to_string_lossy(),
                VCFCodec::new(),
                false,
            )?;
            let result = (|| -> io::Result<()> {
                let indexed = reader.hasIndex()?;
                let implementation =
                    if indexed && AbstractFeatureReader::hasBlockCompressedFileExtension(&path) {
                        "TabixFeatureReader"
                    } else {
                        "TribbleIndexedFeatureReader"
                    };
                log.info([format!("{implementation} hasIndex {indexed}")]);
                if let Some(out) = &mut writer {
                    log.info(["VCFWriter"]);
                    let header = reader
                        .getHeader()
                        .ok_or_else(|| io::Error::other("Missing VCF header"))?;
                    out.writeHeader(header)?;
                }
                let mut progress = ProgressLogger::new(log.clone());
                for item in reader.iterator()? {
                    let variant = item?;
                    let contig = variant.getContig().to_owned();
                    let pos = variant.getStart();
                    if let Some(out) = &mut writer {
                        out.add(variant)?;
                    }
                    progress.recordPosition(Some(&contig), pos);
                }
                Ok(())
            })();
            let closed = reader.close();
            result.and(closed)
        };
        let result = traverse();
        let closed = writer.as_mut().map_or(Ok(()), |out| out.close());
        result.and(closed)?;
        log.info([format!(
            "Done. Elapsed time {:.3} seconds",
            start.elapsed().as_secs_f64()
        )]);
        Ok(0)
    }
    fn printConfigurationInfo(log: &Log) {
        let user = env::var("USER").unwrap_or_default();
        let host = env::var("HOSTNAME").unwrap_or_default();
        log.info([format!(
            "Executing as {user}@{host} on {} {} with Rust",
            env::consts::OS,
            env::consts::ARCH
        )]);
        let defaults = Defaults::allDefaults()
            .into_iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join(" ");
        log.info([defaults]);
    }
}
