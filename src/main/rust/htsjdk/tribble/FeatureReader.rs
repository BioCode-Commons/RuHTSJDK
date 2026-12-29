/*
 * Copyright (c) 2007-2010 by The Broad Institute, Inc. and the Massachusetts Institute of Technology.
 * All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL), Version 2.1 which
 * is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR WARRANTIES OF
 * ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING, WITHOUT LIMITATION, WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT
 * OR OTHER DEFECTS, WHETHER OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR
 * RESPECTIVE TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES OF
 * ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES, ECONOMIC
 * DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER THE BROAD OR MIT SHALL
 * BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT SHALL KNOW OF THE POSSIBILITY OF THE
 * FOREGOING.
 */

//! Feature readers expose whole-file traversal and optional interval lookup.
//! The mutable borrow keeps the codec and any shared seek cursor exclusive
//! until the iterator is dropped.
#![allow(non_snake_case)]

use super::{CloseableTribbleIterator, Feature};
use crate::htsjdk::samtools::util::Locatable;
use std::io;

pub trait FeatureReader {
    type Record: Feature;
    type Header;

    /// Query a one-based closed interval.
    fn query(
        &mut self,
        chr: &str,
        start: i32,
        end: i32,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<Self::Record> + '_>>;

    /// The query(Locatable) overload.
    fn queryLocus(
        &mut self,
        locus: &dyn Locatable,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<Self::Record> + '_>> {
        self.query(
            locus.getContig().unwrap_or_default(),
            locus.getStart(),
            locus.getEnd(),
        )
    }

    fn iterator(&mut self) -> io::Result<Box<dyn CloseableTribbleIterator<Self::Record> + '_>>;
    /// A whole scan whose consumer usually releases each record as it advances.
    /// The default also covers codecs that cannot decode independent batches.
    fn streamingIterator(
        &mut self,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<Self::Record> + '_>> {
        self.iterator()
    }

    fn close(&mut self) -> io::Result<()>;

    /// Fetch the names from the index, loading the index on first use if needed.
    fn getSequenceNames(&mut self) -> io::Result<Vec<&str>>;
    fn getHeader(&self) -> Option<&Self::Header>;

    /// AbstractFeatureReader's default. Readers without an index can still
    /// implement sequential traversal.
    fn hasIndex(&mut self) -> io::Result<bool> {
        Ok(false)
    }
    fn isQueryable(&mut self) -> io::Result<bool> {
        self.hasIndex()
    }
}
