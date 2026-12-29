/*
 * Copyright (c) 2012 The Broad Institute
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

//! A writer takes ownership of each submitted variant. A header may be
//! installed without writing it. Call close to observe pending write errors.
#![allow(non_snake_case)]
use super::super::{VariantAttribute, VariantContext};
use crate::htsjdk::{
    samtools::util::OrderedSpill,
    variant::vcf::{BCFCopyReader, VCFCallBlock, VCFHeader, VCFPlainSite, VCFStreamRecord},
};
use std::io;

pub trait VariantContextWriter {
    fn writeHeader(&mut self, header: &VCFHeader) -> io::Result<()>;
    fn close(&mut self) -> io::Result<()>;
    fn checkError(&self) -> bool;
    fn add(&mut self, vc: VariantContext) -> io::Result<()>;
    fn setHeader(&mut self, header: &VCFHeader) -> io::Result<()>;
    /// Write the blocks that this writer has filled and that other threads still compress. Report
    /// a failure that it would have noticed by now without them. A program that has two writers
    /// for one file calls this after each record: otherwise the threads decide which bytes remain.
    #[doc(hidden)]
    fn settle(&mut self) -> io::Result<()> {
        Ok(())
    }
    /// Copy with ordinary decoded records unless the writer can prove
    /// that both site values and lazy sample bytes are reusable.
    #[doc(hidden)]
    fn copyBCF(&mut self, input: BCFCopyReader) -> io::Result<()> {
        input.copy(self, None, |_, _| {
            unreachable!("no transfer plan installed")
        })
    }
    /// Write a biallelic SNP with no ID, quality, filters or genotypes.
    /// A false result leaves the stream untouched. Use add() in that case.
    fn tryWriteUnfilteredSnp(
        &mut self,
        _contig: &str,
        _position: i32,
        _reference: u8,
        _alternate: u8,
        _info: &[(&str, VariantAttribute)],
    ) -> io::Result<bool> {
        Ok(false)
    }
    /// Apply the same genotype filter set to each canonical GT-only call.
    /// Declining leaves the record and writer unchanged.
    fn tryWriteFilteredCalls(
        &mut self,
        _block: &VCFCallBlock,
        _site: &str,
        _gt: &str,
    ) -> io::Result<bool> {
        Ok(false)
    }
    /// Decline by default so binary and transforming writers receive
    /// the ordinary materialized variant.
    fn tryWritePlainSite(&mut self, _site: &VCFPlainSite) -> io::Result<bool> {
        Ok(false)
    }
    /// Accept only a canonical span of previously encoded temporary
    /// sites, in final order. Transforming, indexed and binary writers
    /// decline before consuming any records.
    #[doc(hidden)]
    fn tryWriteOrderedRun(
        &mut self,
        _header: &VCFHeader,
        _input: &mut OrderedSpill<'_>,
        _count: usize,
    ) -> io::Result<bool> {
        Ok(false)
    }
    /// Accept an unchanged codec-validated reference block if the original
    /// sample column is still valid. Otherwise the caller must decode it.
    fn tryWriteReferenceBlock(
        &mut self,
        _block: &VCFStreamRecord,
        _source: &VCFHeader,
    ) -> io::Result<bool> {
        Ok(false)
    }
    /// Accept only a codec-validated reference block and one new INFO value
    /// under the original sample header. False means emit the parsed variant.
    fn tryWriteReferenceBlockWithInfo(
        &mut self,
        _block: &VCFStreamRecord,
        _key: &str,
        _value: &str,
    ) -> io::Result<bool> {
        Ok(false)
    }
}

macro_rules! forward_writer {
    ($ty:ty) => {
        impl<W: VariantContextWriter + ?Sized> VariantContextWriter for $ty {
            fn writeHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
                (**self).writeHeader(header)
            }
            fn close(&mut self) -> io::Result<()> {
                (**self).close()
            }
            fn checkError(&self) -> bool {
                (**self).checkError()
            }
            fn add(&mut self, vc: VariantContext) -> io::Result<()> {
                (**self).add(vc)
            }
            fn setHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
                (**self).setHeader(header)
            }
            fn settle(&mut self) -> io::Result<()> {
                (**self).settle()
            }
            fn copyBCF(&mut self, input: BCFCopyReader) -> io::Result<()> {
                (**self).copyBCF(input)
            }
            fn tryWriteUnfilteredSnp(
                &mut self,
                contig: &str,
                position: i32,
                reference: u8,
                alternate: u8,
                info: &[(&str, VariantAttribute)],
            ) -> io::Result<bool> {
                (**self).tryWriteUnfilteredSnp(contig, position, reference, alternate, info)
            }
            fn tryWriteFilteredCalls(
                &mut self,
                block: &VCFCallBlock,
                site: &str,
                gt: &str,
            ) -> io::Result<bool> {
                (**self).tryWriteFilteredCalls(block, site, gt)
            }
            fn tryWritePlainSite(&mut self, site: &VCFPlainSite) -> io::Result<bool> {
                (**self).tryWritePlainSite(site)
            }
            fn tryWriteOrderedRun(
                &mut self,
                header: &VCFHeader,
                input: &mut OrderedSpill<'_>,
                count: usize,
            ) -> io::Result<bool> {
                (**self).tryWriteOrderedRun(header, input, count)
            }
            fn tryWriteReferenceBlock(
                &mut self,
                block: &VCFStreamRecord,
                source: &VCFHeader,
            ) -> io::Result<bool> {
                (**self).tryWriteReferenceBlock(block, source)
            }
            fn tryWriteReferenceBlockWithInfo(
                &mut self,
                block: &VCFStreamRecord,
                key: &str,
                value: &str,
            ) -> io::Result<bool> {
                (**self).tryWriteReferenceBlockWithInfo(block, key, value)
            }
        }
    };
}
forward_writer!(&mut W);
forward_writer!(Box<W>);
