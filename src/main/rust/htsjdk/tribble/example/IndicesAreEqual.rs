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

//! Compare two freshly loaded Tribble indexes with Java equals semantics.
#![allow(non_snake_case)]

use crate::htsjdk::tribble::index::{IndexFactory, LoadedIndex};
use std::{
    fs::File,
    io::{self, Write},
};

pub struct IndicesAreEqual;
impl IndicesAreEqual {
    pub fn main(args: &[String]) -> io::Result<i32> {
        Self::mainTo(args, io::stdout())
    }

    pub fn mainTo(args: &[String], mut out: impl Write) -> io::Result<i32> {
        let [first, second] = args else {
            return Ok(Self::printUsage());
        };
        let Some(a) = Self::loadIndex(first)? else {
            return Ok(1);
        };
        let Some(b) = Self::loadIndex(second)? else {
            return Ok(1);
        };
        // Only TabixIndex overrides Object.equals. Linear and interval-tree
        // loads yield two distinct objects, even for the very same filename.
        let equal = matches!((&a, &b), (LoadedIndex::Tabix(left), LoadedIndex::Tabix(right)) if left.equals(right));
        writeln!(
            out,
            "\nindex1: {first}\nindex2: {second}\n  equals() = {equal}"
        )?;
        Ok(0)
    }

    pub fn printUsage() -> i32 {
        crate::err_println!("Usage: java -jar IndicesAreEqual.jar index1 index2");
        crate::err_println!("    Prints out true / false if index1 and index2 are equal");
        1
    }

    pub fn loadIndex(filename: &str) -> io::Result<Option<LoadedIndex>> {
        if File::open(filename).is_err() {
            Self::printUsage();
            return Ok(None);
        }
        let path = crate::htsjdk::samtools::util::IOUtil::absolutePath(filename)?;
        IndexFactory::loadIndex(&path.to_string_lossy()).map(Some)
    }
}
