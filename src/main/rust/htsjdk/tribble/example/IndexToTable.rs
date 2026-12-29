/*
 * Copyright (c) 2010, The Broad Institute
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
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */

//! Convert a Tribble linear index to its textual table representation.
#![allow(non_snake_case)]

use crate::htsjdk::tribble::index::{IndexFactory, LoadedIndex};
use std::{fs::File, io};

pub struct IndexToTable;
impl IndexToTable {
    pub fn main(args: &[String]) -> io::Result<i32> {
        let [input, output] = args else {
            return Ok(Self::printUsage());
        };
        let path = crate::htsjdk::samtools::util::IOUtil::absolutePath(input)?;
        let LoadedIndex::Linear(index) = IndexFactory::loadIndex(&path.to_string_lossy())? else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected LinearIndex",
            ));
        };
        let file = match File::create(output) {
            Ok(file) => file,
            Err(e) => {
                crate::err_println!("{output}: {e}");
                return Ok(1);
            }
        };
        index.writeTable(file)?;
        Ok(0)
    }

    pub fn printUsage() -> i32 {
        crate::err_println!("Usage: java -jar IndexToTable.jar index.file output.table");
        1
    }
}
