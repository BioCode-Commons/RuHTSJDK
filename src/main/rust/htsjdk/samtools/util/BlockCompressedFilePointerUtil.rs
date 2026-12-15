/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! Virtual file pointers for BGZF, following HTSJDK 5.0.0.
//!
//! The upper 48 bits hold a byte address in the compressed file. The lower
//! 16 bits hold a byte offset in the uncompressed block. Pointers retain the
//! signed bit pattern of Java `long`, including when the sign bit is set.

#![allow(non_snake_case)] // Keep the HTSJDK method names.

/// Operations on the packed pointers used in BGZF indexes.
pub struct BlockCompressedFilePointerUtil;

impl BlockCompressedFilePointerUtil {
    const SHIFT_AMOUNT: u32 = 16;
    pub const MAX_BLOCK_ADDRESS: i64 = 0xFFFF_FFFF_FFFF;
    pub const MAX_OFFSET: i32 = 0xFFFF;

    /// Return -1, 0 or 1 in unsigned file order.
    #[inline]
    pub fn compare(vfp1: i64, vfp2: i64) -> i32 {
        (vfp1 as u64).cmp(&(vfp2 as u64)) as i32
    }

    /// HTSJDK tests whether the second address equals the first or is one
    /// byte higher. This directional comparison ignores both in-block offsets.
    #[inline]
    pub fn areInSameOrAdjacentBlocks(vfp1: i64, vfp2: i64) -> bool {
        let first = Self::getBlockAddress(vfp1);
        let second = Self::getBlockAddress(vfp2);
        (second - first) as u64 <= 1
    }

    /// Java `makeFilePointer(long)`. Point at the first byte of the block.
    #[inline]
    pub fn makeFilePointerAtStart(block_address: i64) -> Result<i64, String> {
        Self::makeFilePointer(block_address, 0)
    }

    /// Java `makeFilePointer(long, int)`. Pack the address and offset.
    ///
    /// Invalid arguments return the upstream `IllegalArgumentException` message.
    #[inline]
    pub fn makeFilePointer(block_address: i64, block_offset: i32) -> Result<i64, String> {
        // A single unsigned range check rejects negative and oversized fields.
        if ((block_address as u64) >> 48) | u64::from((block_offset as u32) >> 16) != 0 {
            return Err(Self::invalid_pointer(block_address, block_offset));
        }
        Ok((block_address << Self::SHIFT_AMOUNT) | i64::from(block_offset))
    }

    #[cold]
    fn invalid_pointer(block_address: i64, block_offset: i32) -> String {
        // The order matters when both arguments are invalid.
        if block_offset < 0 {
            format!("Negative blockOffset {block_offset} not allowed.")
        } else if block_address < 0 {
            format!("Negative blockAddress {block_address} not allowed.")
        } else if block_offset > Self::MAX_OFFSET {
            format!("blockOffset {block_offset} too large.")
        } else {
            format!("blockAddress {block_address} too large.")
        }
    }

    /// Extract the byte address of the compressed block.
    #[inline]
    pub const fn getBlockAddress(vfp: i64) -> i64 {
        (vfp >> Self::SHIFT_AMOUNT) & Self::MAX_BLOCK_ADDRESS
    }

    /// Extract the byte offset within the uncompressed block.
    #[inline]
    pub const fn getBlockOffset(vfp: i64) -> i32 {
        (vfp as i32) & Self::MAX_OFFSET
    }

    /// Shift the block address by a signed byte count, preserving the offset.
    /// HTSJDK leaves every negative packed value unchanged. For other pointers,
    /// Java long addition wraps before the address bounds check.
    #[inline]
    pub fn shift(vfp: i64, offset: i64) -> Result<i64, String> {
        if vfp < 0 {
            return Ok(vfp);
        }
        let address = Self::getBlockAddress(vfp).wrapping_add(offset);
        Self::makeFilePointer(address, Self::getBlockOffset(vfp))
    }

    /// Render the signed decimal pointer, its bits in hex and its two fields.
    #[inline]
    pub fn asString(vfp: i64) -> String {
        format!(
            "{vfp}(0x{vfp:x}): (block address: {}, offset: {})",
            Self::getBlockAddress(vfp),
            Self::getBlockOffset(vfp)
        )
    }

    /// Render the two fields as decimal `address:offset`.
    #[inline]
    pub fn asAddressOffsetString(vfp: i64) -> String {
        format!(
            "{}:{}",
            Self::getBlockAddress(vfp),
            Self::getBlockOffset(vfp)
        )
    }
}
