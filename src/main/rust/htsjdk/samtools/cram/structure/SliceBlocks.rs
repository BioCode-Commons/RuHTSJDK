/*
 * Copyright (c) 2019 The Broad Institute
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

//! A slice has one core block and a map of external blocks. Reading accepts
//! any order. Writing emits core first, followed by ascending signed IDs.
#![allow(non_snake_case)]
use super::block::{Block, BlockContentType as Content};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::cram::{common::CRAMVersion, io::CramInput, CRAMException};
use std::{
    collections::BTreeMap,
    io::{self, ErrorKind, Write},
};

#[derive(Clone, Debug)]
pub struct SliceBlocks {
    core: Block,
    external: BTreeMap<i32, Block>,
}
impl SliceBlocks {
    pub fn new(
        core: impl Into<Option<Block>>,
        external: impl Into<Option<Vec<Block>>>,
    ) -> io::Result<Self> {
        let core = core.into().ok_or_else(|| {
            thrown::argument(
                ErrorKind::InvalidInput,
                "A core block is required cannot be null.",
            )
        })?;
        let blocks = external
            .into()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| thrown::argument(ErrorKind::InvalidInput, "A core block is required"))?;
        if core.getContentType() != Content::CORE {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                "Invalid slice core block",
            ));
        }
        let mut external = BTreeMap::new();
        for block in blocks {
            Self::insert(&mut external, block)?;
        }
        Ok(Self { core, external })
    }
    /// The stream constructor accepts a core-only slice. Building read
    /// streams later requires at least one external block.
    pub fn fromInputStream(
        version: &CRAMVersion,
        number_of_blocks: i32,
        input: &mut (impl CramInput + ?Sized),
    ) -> io::Result<Self> {
        let mut core = None;
        let mut external = BTreeMap::new();
        for _ in 0..number_of_blocks {
            let block = Block::read(version, input)?;
            match block.getContentType() {
                Content::CORE => {
                    if core.is_some() {
                        return Err(thrown::argument(
                            ErrorKind::InvalidInput,
                            "Can't reset slice core block",
                        ));
                    }
                    core = Some(block);
                }
                Content::EXTERNAL => Self::insert(&mut external, block)?,
                kind => {
                    return Err(thrown::runtime(
                        ErrorKind::InvalidData,
                        format!("Not a slice block, content type id {kind}"),
                    ))
                }
            }
        }
        let core = core.ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidData,
                CRAMException::withMessage(
                    "A core block is required in a CRAM stream but none was found.",
                ),
            )
        })?;
        Ok(Self { core, external })
    }
    fn insert(external: &mut BTreeMap<i32, Block>, block: Block) -> io::Result<()> {
        if block.getContentType() != Content::EXTERNAL {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                "Invalid external block",
            ));
        }
        let id = block.getContentId();
        if let Some(existing) = external.get(&id) {
            return Err(io::Error::new(ErrorKind::InvalidData,CRAMException::withMessage(format!(
                "Attempt to add a duplicate block (id {id} of type {}) to compression header encoding map. Existing block is of type {}.",
                block.getContentType(),existing.getContentType()
            ))));
        }
        external.insert(id, block);
        Ok(())
    }
    pub fn getCoreBlock(&self) -> &Block {
        &self.core
    }
    pub fn getExternalBlock(&self, id: i32) -> Option<&Block> {
        self.external.get(&id)
    }
    pub fn getExternalContentIDs(&self) -> Vec<i32> {
        self.external.keys().copied().collect()
    }
    pub fn getNumberOfExternalBlocks(&self) -> i32 {
        self.external.len() as i32
    }
    pub fn writeBlocks(
        &self,
        version: &CRAMVersion,
        output: &mut (impl Write + ?Sized),
    ) -> io::Result<()> {
        self.core.write(version, output)?;
        for block in self.external.values() {
            block.write(version, output)?;
        }
        Ok(())
    }
}
