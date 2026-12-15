/*
 * The MIT License
 *
 * Copyright (c) 2019 The Broad Institute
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

//! Case-sensitive file extensions. Only VCF_LIST carries a defined order.
pub struct FileExtensions;
impl FileExtensions {
    pub const FASTA: &'static [&'static str] = &[
        ".fasta",
        ".fasta.gz",
        ".fas",
        ".fas.gz",
        ".fa",
        ".fa.gz",
        ".fna",
        ".fna.gz",
        ".txt",
        ".txt.gz",
    ];
    pub const FASTA_INDEX: &'static str = ".fai";
    pub const SAM: &'static str = ".sam";
    pub const BAM: &'static str = ".bam";
    pub const BAI_INDEX: &'static str = ".bai";
    pub const CRAM: &'static str = ".cram";
    pub const CRAM_INDEX: &'static str = ".crai";
    pub const BED: &'static str = ".bed";
    pub const TABIX_INDEX: &'static str = ".tbi";
    pub const TRIBBLE_INDEX: &'static str = ".idx";
    pub const VCF: &'static str = ".vcf";
    pub const VCF_INDEX: &'static str = Self::TRIBBLE_INDEX;
    pub const BCF: &'static str = ".bcf";
    pub const COMPRESSED_VCF_BGZ: &'static str = ".vcf.bgz";
    pub const COMPRESSED_VCF: &'static str = ".vcf.gz";
    pub const COMPRESSED_VCF_INDEX: &'static str = Self::TABIX_INDEX;
    pub const VCF_LIST: &'static [&'static str] = &[
        Self::VCF,
        Self::COMPRESSED_VCF,
        Self::COMPRESSED_VCF_BGZ,
        Self::BCF,
    ];
    pub const INTERVAL_LIST: &'static str = ".interval_list";
    pub const COMPRESSED_INTERVAL_LIST: &'static str = ".interval_list.gz";
    pub const DICT: &'static str = ".dict";
    pub const GZI: &'static str = ".gzi";
    pub const SBI: &'static str = ".sbi";
    pub const CSI: &'static str = ".csi";
    pub const MD5: &'static str = ".md5";
    pub const BLOCK_COMPRESSED: &'static [&'static str] = &[".gz", ".gzip", ".bgz", ".bgzf"];
    pub const GFF3: &'static [&'static str] = &[".gff3", ".gff", ".gff3.gz", ".gff.gz"];
}
