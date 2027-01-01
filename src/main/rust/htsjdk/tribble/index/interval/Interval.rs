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

//! Rust adaptation of HTSJDK 5.0.0's interval index entry.
#![allow(non_snake_case)]
use super::super::Block;
use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
};

/// A closed coordinate range and an optional owned file block. Coordinates
/// alone determine ordering, equality and overlap.
#[derive(Clone, Debug)]
pub struct Interval {
    pub start: i32,
    pub end: i32,
    block: Option<Block>,
}

impl Interval {
    /// The Java constructor checks coordinate order only under assertions.
    pub const fn new(start: i32, end: i32) -> Self {
        Self {
            start,
            end,
            block: None,
        }
    }

    pub fn withBlock(start: i32, end: i32, block: impl Into<Option<Block>>) -> Self {
        Self {
            start,
            end,
            block: block.into(),
        }
    }

    /// Java calls other.getClass() before comparing the two coordinate pairs.
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> Result<bool, &'static str> {
        let other = other
            .into()
            .ok_or("Cannot invoke \"Object.getClass()\" because \"other\" is null")?;
        Ok(self == other)
    }

    pub const fn hashCode(&self) -> i32 {
        self.start
    }

    pub fn compareTo(&self, other: &Self) -> i32 {
        match self.cmp(other) {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        }
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }

    pub const fn overlaps(&self, other: &Self) -> bool {
        self.start <= other.end && other.start <= self.end
    }

    pub fn getBlock(&self) -> Option<&Block> {
        self.block.as_ref()
    }

    /// Mutable access to the stored block mirrors mutation through getBlock().
    pub(crate) fn getBlockMut(&mut self) -> Option<&mut Block> {
        self.block.as_mut()
    }
}

impl PartialEq for Interval {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start && self.end == other.end
    }
}
impl Eq for Interval {}
impl Hash for Interval {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.start.hash(state);
    }
}
impl Ord for Interval {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.start, self.end).cmp(&(other.start, other.end))
    }
}
impl PartialOrd for Interval {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Interval[{}, {}]", self.start, self.end)
    }
}
