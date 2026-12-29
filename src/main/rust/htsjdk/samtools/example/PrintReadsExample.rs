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

//! Read every alignment, optionally decoding eagerly and copying to BAM.
#![allow(non_snake_case)]

use crate::htsjdk::samtools::{
    util::{Log, ProgressLogger},
    Defaults, SAMFileWriterFactory, SamReader, SamReaderFactory, SamReaderFactoryOption,
    ValidationStringency,
};
use std::{env, error::Error, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub struct PrintReadsExample;
impl PrintReadsExample {
    /// Return the command's exit status without exiting the caller.
    pub fn main(args: &[String]) -> Result<i32> {
        if args.len() < 2 {
            println!(
                "Usage: htsjdk.samtools.example.PrintReadsExample inFile eagerDecode [outFile]"
            );
            return Ok(1);
        }
        let start = Instant::now();
        let log = Log::getInstance("htsjdk.samtools.example.PrintReadsExample");
        log.info([format!("Start with args:[{}]", args.join(", "))]);
        Self::printConfigurationInfo(&log);
        let mut factory = SamReaderFactory::makeDefault();
        factory.setValidationStringency(ValidationStringency::SILENT);
        if args[1].eq_ignore_ascii_case("true") {
            factory.enable([SamReaderFactoryOption::EAGERLY_DECODE]);
        }
        let mut reader = factory.open(&args[0])?;
        let result = (|| -> Result<()> {
            let mut writer = if let Some(path) = args.get(2) {
                let header = reader
                    .getFileHeader()
                    .ok_or("Missing SAM header")?
                    .tryClone()?;
                Some(SAMFileWriterFactory::new().makeBAMWriter(header, true, path)?)
            } else {
                None
            };
            let traverse = (|| -> Result<()> {
                let mut progress = ProgressLogger::withFrequency(log.clone(), 1_000_000)?;
                for record in reader.iterator()? {
                    let record = record?;
                    progress.record(&record)?;
                    if let Some(out) = &mut writer {
                        out.addAlignment(record)?;
                    }
                }
                Ok(())
            })();
            let closed = writer.as_mut().map_or(Ok(()), |out| out.close());
            traverse?;
            closed?;
            Ok(())
        })();
        let closed = reader.close();
        result?;
        closed?;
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
            .map(|(name, value)| format!("{name}:{value}"))
            .collect::<Vec<_>>()
            .join(" ");
        log.info([defaults]);
    }
}
