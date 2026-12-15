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

//! Per-contig query and I/O operations. The concrete Rust type supplies the
//! constructor and type identifier used by AbstractIndex during decoding.
#![allow(non_snake_case)]
use super::{Block, IndexType};
use crate::htsjdk::tribble::util::{LittleEndianInputStream, LittleEndianOutputStream};
use std::io::{self, Read, Write};

pub trait ChrIndex: Default + PartialEq {
    const INDEX_TYPE: IndexType;
    const CLASS_NAME: &'static str;
    fn getName(&self) -> &str;
    /// The overload without bounds can return null for a tree-backed index.
    fn getAllBlocks(&self) -> Option<&[Block]>;
    fn getBlocks(&self, start: i32, end: i32) -> io::Result<Vec<Block>>;
    fn write<W: Write>(&self, output: &mut LittleEndianOutputStream<W>) -> io::Result<()>;
    fn read<R: Read>(&mut self, input: &mut LittleEndianInputStream<R>) -> io::Result<()>;
    fn isCurrentVersion(&self) -> bool {
        true
    }
}
