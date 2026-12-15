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

//! VCF field names, separators, header offsets and missing-value spellings.
#![allow(non_upper_case_globals)]

pub struct VCFConstants;
impl VCFConstants {
    /// Locale.US as returned by Java Locale.toString(). Numeric formatting
    /// always uses the decimal point, regardless of the host locale.
    pub const VCF_LOCALE: &'static str = "en_US";

    pub const ANCESTRAL_ALLELE_KEY: &'static str = "AA";
    pub const ALLELE_COUNT_KEY: &'static str = "AC";
    pub const ALLELE_FREQUENCY_KEY: &'static str = "AF";
    pub const ALLELE_NUMBER_KEY: &'static str = "AN";
    pub const RMS_BASE_QUALITY_KEY: &'static str = "BQ";
    pub const CIGAR_KEY: &'static str = "CIGAR";
    pub const DBSNP_KEY: &'static str = "DB";
    pub const DEPTH_KEY: &'static str = "DP";
    pub const END_KEY: &'static str = "END";
    pub const GENOTYPE_FILTER_KEY: &'static str = "FT";
    pub const GENOTYPE_KEY: &'static str = "GT";
    pub const GENOTYPE_POSTERIORS_KEY: &'static str = "GP";
    pub const GENOTYPE_QUALITY_KEY: &'static str = "GQ";
    pub const GENOTYPE_ALLELE_DEPTHS: &'static str = "AD";
    pub const GENOTYPE_PL_KEY: &'static str = "PL";
    pub const EXPECTED_ALLELE_COUNT_KEY: &'static str = "EC";
    #[deprecated(note = "Older VCF files may contain log10-scaled GL values")]
    pub const GENOTYPE_LIKELIHOODS_KEY: &'static str = "GL";
    pub const HAPMAP2_KEY: &'static str = "H2";
    pub const HAPMAP3_KEY: &'static str = "H3";
    pub const HAPLOTYPE_QUALITY_KEY: &'static str = "HQ";
    pub const RMS_MAPPING_QUALITY_KEY: &'static str = "MQ";
    pub const MAPPING_QUALITY_ZERO_KEY: &'static str = "MQ0";
    pub const SAMPLE_NUMBER_KEY: &'static str = "NS";
    pub const PHASE_QUALITY_KEY: &'static str = "PQ";
    pub const PHASE_SET_KEY: &'static str = "PS";
    pub const OLD_DEPTH_KEY: &'static str = "RD";
    pub const STRAND_BIAS_KEY: &'static str = "SB";
    pub const SOMATIC_KEY: &'static str = "SOMATIC";
    pub const VALIDATED_KEY: &'static str = "VALIDATED";
    pub const THOUSAND_GENOMES_KEY: &'static str = "1000G";
    pub const SVTYPE: &'static str = "SVTYPE";

    pub const FORMAT_FIELD_SEPARATOR: &'static str = ":";
    pub const GENOTYPE_FIELD_SEPARATOR: &'static str = ":";
    pub const GENOTYPE_FIELD_SEPARATOR_CHAR: char = ':';
    pub const FIELD_SEPARATOR: &'static str = "\t";
    pub const FIELD_SEPARATOR_CHAR: char = '\t';
    pub const FILTER_CODE_SEPARATOR: &'static str = ";";
    pub const INFO_FIELD_ARRAY_SEPARATOR: &'static str = ",";
    pub const INFO_FIELD_ARRAY_SEPARATOR_CHAR: char = ',';
    pub const ID_FIELD_SEPARATOR: &'static str = ";";
    pub const INFO_FIELD_SEPARATOR: &'static str = ";";
    pub const INFO_FIELD_SEPARATOR_CHAR: char = ';';
    pub const UNPHASED: &'static str = "/";
    pub const PHASED: &'static str = "|";
    pub const PHASED_SWITCH_PROB_v3: &'static str = "\\";
    pub const PHASING_TOKENS: &'static str = "/|\\";

    pub const FILTER_HEADER_START: &'static str = "##FILTER";
    pub const FORMAT_HEADER_START: &'static str = "##FORMAT";
    pub const INFO_HEADER_START: &'static str = "##INFO";
    pub const ALT_HEADER_KEY: &'static str = "ALT";
    pub const ALT_HEADER_START: &'static str = "##ALT";
    pub const CONTIG_HEADER_KEY: &'static str = "contig";
    pub const CONTIG_HEADER_START: &'static str = "##contig";
    pub const ALT_HEADER_OFFSET: i32 = Self::ALT_HEADER_START.len() as i32 + 1;
    pub const PEDIGREE_HEADER_KEY: &'static str = "PEDIGREE";
    pub const PEDIGREE_HEADER_START: &'static str = "##PEDIGREE";
    pub const PEDIGREE_HEADER_OFFSET: i32 = Self::PEDIGREE_HEADER_START.len() as i32 + 1;
    pub const SAMPLE_HEADER_KEY: &'static str = "SAMPLE";
    pub const SAMPLE_HEADER_START: &'static str = "##SAMPLE";
    pub const SAMPLE_HEADER_OFFSET: i32 = Self::SAMPLE_HEADER_START.len() as i32 + 1;
    pub const META_HEADER_KEY: &'static str = "META";
    pub const META_HEADER_START: &'static str = "##META";
    pub const META_HEADER_OFFSET: i32 = Self::META_HEADER_START.len() as i32 + 1;

    pub const DELETION_ALLELE_v3: char = 'D';
    pub const INSERTION_ALLELE_v3: char = 'I';
    pub const SPANNING_DELETION_ALLELE: char = '*';
    pub const NO_CALL_ALLELE: char = '.';
    pub const NULL_ALLELE: char = '-';

    pub const UNFILTERED: &'static str = ".";
    pub const PASSES_FILTERS_v3: &'static str = "0";
    pub const PASSES_FILTERS_v4: &'static str = "PASS";
    pub const EMPTY_ID_FIELD: &'static str = ".";
    pub const EMPTY_INFO_FIELD: &'static str = ".";
    pub const EMPTY_ALTERNATE_ALLELE_FIELD: &'static str = ".";
    pub const MISSING_VALUE_v4: &'static str = ".";
    pub const MISSING_QUALITY_v3: &'static str = "-1";
    pub const MISSING_QUALITY_v3_DOUBLE: f64 = -1.0;
    pub const MISSING_GENOTYPE_QUALITY_v3: &'static str = "-1";
    pub const MISSING_HAPLOTYPE_QUALITY_v3: &'static str = "-1";
    pub const MISSING_DEPTH_v3: &'static str = "-1";
    pub const UNBOUNDED_ENCODING_v4: &'static str = ".";
    pub const UNBOUNDED_ENCODING_v3: &'static str = "-1";
    pub const PER_ALTERNATE_COUNT: &'static str = "A";
    pub const PER_ALLELE_COUNT: &'static str = "R";
    pub const PER_GENOTYPE_COUNT: &'static str = "G";
    pub const EMPTY_ALLELE: &'static str = ".";
    pub const EMPTY_GENOTYPE: &'static str = "./.";
    pub const MAX_GENOTYPE_QUAL: i32 = 99;
    pub const VCF_ENCODING_EPSILON: f64 = 0.00005;
}
