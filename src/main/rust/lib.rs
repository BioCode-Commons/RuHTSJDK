//! Native Rust components corresponding to the HTSJDK 5.0.0 package tree.
#![forbid(unsafe_code)]
// See `system_err`.
#![deny(clippy::print_stderr)]

pub mod system_err;
pub mod throwable;

#[cfg(test)]
mod testing;

pub mod htsjdk {
    pub mod annotations {
        #[path = "BetaAPI.rs"]
        mod beta_api;
        #[path = "InternalAPI.rs"]
        mod internal_api;

        pub use beta_api::BetaAPI;
        pub use internal_api::InternalAPI;
    }

    #[doc = crate::beta_api_notice!()]
    pub mod beta {
        #[doc = crate::beta_api_notice!()]
        pub mod codecs {
            pub mod hapref {
                pub mod fasta {
                    #[path = "FASTACodecV1_0.rs"]
                    mod fasta_codec_v1_0;
                    #[path = "FASTADecoderV1_0.rs"]
                    mod fasta_decoder_v1_0;

                    pub use fasta_codec_v1_0::FASTACodecV1_0;
                    pub use fasta_decoder_v1_0::FASTADecoderV1_0;
                }
            }

            pub mod reads {
                #[path = "ReadsCodecUtils.rs"]
                mod reads_codec_utils;

                #[doc = crate::internal_api_notice!()]
                pub use reads_codec_utils::ReadsCodecUtils;

                pub mod bam {
                    #[path = "BAMCodec.rs"]
                    mod bam_codec;
                    #[path = "BAMDecoder.rs"]
                    mod bam_decoder;
                    #[path = "BAMDecoderOptions.rs"]
                    mod bam_decoder_options;
                    #[path = "BAMEncoder.rs"]
                    mod bam_encoder;
                    #[path = "BAMEncoderOptions.rs"]
                    mod bam_encoder_options;

                    #[doc = crate::internal_api_notice!()]
                    pub use bam_codec::BAMCodec;
                    #[doc = crate::internal_api_notice!()]
                    pub use bam_decoder::BAMDecoder;
                    pub use bam_decoder_options::BAMDecoderOptions;
                    pub use bam_encoder::BAMEncoder;
                    pub use bam_encoder_options::BAMEncoderOptions;

                    #[allow(non_snake_case)]
                    pub mod bamV1_0 {
                        #[path = "BAMCodecV1_0.rs"]
                        mod bam_codec_v1_0;
                        #[path = "BAMDecoderV1_0.rs"]
                        mod bam_decoder_v1_0;
                        #[path = "BAMEncoderV1_0.rs"]
                        mod bam_encoder_v1_0;

                        pub use bam_codec_v1_0::BAMCodecV1_0;
                        pub use bam_decoder_v1_0::BAMDecoderV1_0;
                        pub use bam_encoder_v1_0::BAMEncoderV1_0;
                    }
                }

                pub mod cram {
                    #[path = "CRAMCodec.rs"]
                    mod cram_codec;
                    #[path = "CRAMDecoder.rs"]
                    mod cram_decoder;
                    #[path = "CRAMDecoderOptions.rs"]
                    mod cram_decoder_options;
                    #[path = "CRAMEncoder.rs"]
                    mod cram_encoder;
                    #[path = "CRAMEncoderOptions.rs"]
                    mod cram_encoder_options;

                    #[doc = crate::internal_api_notice!()]
                    pub use cram_codec::CRAMCodec;
                    #[doc = crate::internal_api_notice!()]
                    pub use cram_decoder::{CRAMDecoder, CRAMIteratorMonitor};
                    pub use cram_decoder_options::{
                        CRAMDecoderOptions, CRAMOptionsError, PluginReferenceSource,
                    };
                    #[doc = crate::internal_api_notice!()]
                    pub use cram_encoder::CRAMEncoder;
                    pub use cram_encoder_options::CRAMEncoderOptions;

                    #[allow(non_snake_case)]
                    pub mod cramV2_1 {
                        #[path = "CRAMCodecV2_1.rs"]
                        mod cram_codec_v2_1;
                        #[path = "CRAMDecoderV2_1.rs"]
                        mod cram_decoder_v2_1;
                        #[path = "CRAMEncoderV2_1.rs"]
                        mod cram_encoder_v2_1;

                        pub use cram_codec_v2_1::CRAMCodecV2_1;
                        pub use cram_decoder_v2_1::CRAMDecoderV2_1;
                        pub use cram_encoder_v2_1::CRAMEncoderV2_1;
                    }

                    #[allow(non_snake_case)]
                    pub mod cramV3_0 {
                        #[path = "CRAMCodecV3_0.rs"]
                        mod cram_codec_v3_0;
                        #[path = "CRAMDecoderV3_0.rs"]
                        mod cram_decoder_v3_0;
                        #[path = "CRAMEncoderV3_0.rs"]
                        mod cram_encoder_v3_0;

                        pub use cram_codec_v3_0::CRAMCodecV3_0;
                        pub use cram_decoder_v3_0::CRAMDecoderV3_0;
                        pub use cram_encoder_v3_0::CRAMEncoderV3_0;
                    }

                    #[allow(non_snake_case)]
                    pub mod cramV3_1 {
                        #[path = "CRAMCodecV3_1.rs"]
                        mod cram_codec_v3_1;
                        #[path = "CRAMDecoderV3_1.rs"]
                        mod cram_decoder_v3_1;
                        #[path = "CRAMEncoderV3_1.rs"]
                        mod cram_encoder_v3_1;

                        pub use cram_codec_v3_1::CRAMCodecV3_1;
                        pub use cram_decoder_v3_1::CRAMDecoderV3_1;
                        pub use cram_encoder_v3_1::CRAMEncoderV3_1;
                    }
                }

                pub mod htsget {
                    #[path = "HtsgetBAMCodec.rs"]
                    mod htsget_bam_codec;
                    #[path = "HtsgetBAMDecoder.rs"]
                    mod htsget_bam_decoder;

                    pub use htsget_bam_codec::HtsgetBAMCodec;
                    pub use htsget_bam_decoder::HtsgetBAMDecoder;

                    #[allow(non_snake_case)]
                    pub mod htsgetBAMV1_2 {
                        #[path = "HtsgetBAMCodecV1_2.rs"]
                        mod htsget_bam_codec_v1_2;
                        #[path = "HtsgetBAMDecoderV1_2.rs"]
                        mod htsget_bam_decoder_v1_2;

                        pub use htsget_bam_codec_v1_2::HtsgetBAMCodecV1_2;
                        pub use htsget_bam_decoder_v1_2::HtsgetBAMDecoderV1_2;
                    }
                }

                pub mod sam {
                    #[path = "SAMCodec.rs"]
                    mod sam_codec;
                    #[path = "SAMDecoder.rs"]
                    mod sam_decoder;
                    #[path = "SAMEncoder.rs"]
                    mod sam_encoder;

                    #[doc = crate::internal_api_notice!()]
                    pub use sam_codec::SAMCodec;
                    #[doc = crate::internal_api_notice!()]
                    pub use sam_decoder::SAMDecoder;
                    pub use sam_encoder::SAMEncoder;

                    #[allow(non_snake_case)]
                    pub mod samV1_0 {
                        #[path = "SAMCodecV1_0.rs"]
                        mod sam_codec_v1_0;
                        #[path = "SAMDecoderV1_0.rs"]
                        mod sam_decoder_v1_0;
                        #[path = "SAMEncoderV1_0.rs"]
                        mod sam_encoder_v1_0;

                        pub use sam_codec_v1_0::SAMCodecV1_0;
                        pub use sam_decoder_v1_0::SAMDecoderV1_0;
                        #[doc = crate::internal_api_notice!()]
                        pub use sam_encoder_v1_0::SAMEncoderV1_0;
                    }
                }
            }

            pub mod variants {
                pub mod vcf {
                    #[path = "VariantsCodecUtils.rs"]
                    mod variants_codec_utils;
                    #[path = "VCFCodec.rs"]
                    mod vcf_codec;
                    #[path = "VCFDecoder.rs"]
                    mod vcf_decoder;
                    #[path = "VCFEncoder.rs"]
                    mod vcf_encoder;

                    #[doc = crate::internal_api_notice!()]
                    pub use variants_codec_utils::VariantsCodecUtils;
                    #[doc = crate::internal_api_notice!()]
                    pub use vcf_codec::VCFCodec;
                    #[doc = crate::internal_api_notice!()]
                    pub use vcf_decoder::VCFDecoder;
                    #[doc = crate::internal_api_notice!()]
                    pub use vcf_encoder::VCFEncoder;

                    pub mod vcfv3_2 {
                        #[path = "VCFCodecV3_2.rs"]
                        mod vcf_codec_v3_2;
                        #[path = "VCFDecoderV3_2.rs"]
                        mod vcf_decoder_v3_2;
                        #[path = "VCFEncoderV3_2.rs"]
                        mod vcf_encoder_v3_2;

                        pub use vcf_codec_v3_2::VCFCodecV3_2;
                        pub use vcf_decoder_v3_2::VCFDecoderV3_2;
                        pub use vcf_encoder_v3_2::VCFEncoderV3_2;
                    }

                    pub mod vcfv3_3 {
                        #[path = "VCFCodecV3_3.rs"]
                        mod vcf_codec_v3_3;
                        #[path = "VCFDecoderV3_3.rs"]
                        mod vcf_decoder_v3_3;
                        #[path = "VCFEncoderV3_3.rs"]
                        mod vcf_encoder_v3_3;

                        pub use vcf_codec_v3_3::VCFCodecV3_3;
                        pub use vcf_decoder_v3_3::VCFDecoderV3_3;
                        pub use vcf_encoder_v3_3::VCFEncoderV3_3;
                    }

                    pub mod vcfv4_0 {
                        #[path = "VCFCodecV4_0.rs"]
                        mod vcf_codec_v4_0;
                        #[path = "VCFDecoderV4_0.rs"]
                        mod vcf_decoder_v4_0;
                        #[path = "VCFEncoderV4_0.rs"]
                        mod vcf_encoder_v4_0;

                        pub use vcf_codec_v4_0::VCFCodecV4_0;
                        pub use vcf_decoder_v4_0::VCFDecoderV4_0;
                        pub use vcf_encoder_v4_0::VCFEncoderV4_0;
                    }

                    pub mod vcfv4_1 {
                        #[path = "VCFCodecV4_1.rs"]
                        mod vcf_codec_v4_1;
                        #[path = "VCFDecoderV4_1.rs"]
                        mod vcf_decoder_v4_1;
                        #[path = "VCFEncoderV4_1.rs"]
                        mod vcf_encoder_v4_1;

                        pub use vcf_codec_v4_1::VCFCodecV4_1;
                        pub use vcf_decoder_v4_1::VCFDecoderV4_1;
                        pub use vcf_encoder_v4_1::VCFEncoderV4_1;
                    }

                    pub mod vcfv4_2 {
                        #[path = "VCFCodecV4_2.rs"]
                        mod vcf_codec_v4_2;
                        #[path = "VCFDecoderV4_2.rs"]
                        mod vcf_decoder_v4_2;
                        #[path = "VCFEncoderV4_2.rs"]
                        mod vcf_encoder_v4_2;

                        pub use vcf_codec_v4_2::VCFCodecV4_2;
                        pub use vcf_decoder_v4_2::VCFDecoderV4_2;
                        pub use vcf_encoder_v4_2::VCFEncoderV4_2;
                    }

                    pub mod vcfv4_3 {
                        #[path = "VCFCodecV4_3.rs"]
                        mod vcf_codec_v4_3;
                        #[path = "VCFDecoderV4_3.rs"]
                        mod vcf_decoder_v4_3;

                        pub use vcf_codec_v4_3::VCFCodecV4_3;
                        pub use vcf_decoder_v4_3::VCFDecoderV4_3;
                    }
                }
            }
        }

        #[doc = crate::beta_api_notice!()]
        pub mod exception {
            #[path = "HtsjdkException.rs"]
            mod htsjdk_exception;
            #[path = "HtsjdkIOException.rs"]
            mod htsjdk_io_exception;
            #[path = "HtsjdkPluginException.rs"]
            mod htsjdk_plugin_exception;
            #[path = "HtsjdkUnsupportedOperationException.rs"]
            mod htsjdk_unsupported_operation_exception;

            pub use htsjdk_exception::HtsjdkException;
            pub use htsjdk_io_exception::HtsjdkIOException;
            pub use htsjdk_plugin_exception::HtsjdkPluginException;
            pub use htsjdk_unsupported_operation_exception::HtsjdkUnsupportedOperationException;
        }

        #[doc = crate::beta_api_notice!()]
        pub mod io {
            #[path = "IOPathUtils.rs"]
            mod io_path_utils;

            pub use io_path_utils::IOPathUtils;

            pub mod bundle {
                #[path = "BundleBuilder.rs"]
                mod bundle_builder;
                #[path = "Bundle.rs"]
                mod bundle_impl;
                #[path = "BundleJSON.rs"]
                mod bundle_json;
                #[path = "BundleResource.rs"]
                mod bundle_resource;
                #[path = "BundleResourceBase.rs"]
                mod bundle_resource_base;
                #[path = "BundleResourceType.rs"]
                mod bundle_resource_type;
                #[path = "InputStreamResource.rs"]
                mod input_stream_resource;
                #[path = "IOPathResource.rs"]
                mod io_path_resource;
                #[path = "OutputStreamResource.rs"]
                mod output_stream_resource;
                #[path = "SeekableStreamResource.rs"]
                mod seekable_stream_resource;
                #[path = "SignatureStream.rs"]
                mod signature_stream;

                pub use bundle_builder::BundleBuilder;
                pub use bundle_impl::Bundle;
                pub use bundle_json::BundleJSON;
                pub use bundle_resource::{BundleResource, BundleResourceError};
                pub use bundle_resource_base::BundleResourceBase;
                pub use bundle_resource_type::BundleResourceType;
                pub use input_stream_resource::InputStreamResource;
                pub use io_path_resource::IOPathResource;
                pub use output_stream_resource::OutputStreamResource;
                pub use seekable_stream_resource::SeekableStreamResource;
                pub use signature_stream::SignatureStream;
            }
        }

        #[doc = crate::beta_api_notice!()]
        pub mod plugin {
            #[path = "HtsCodec.rs"]
            mod hts_codec;
            #[path = "HtsContentType.rs"]
            mod hts_content_type;
            #[path = "HtsDecoder.rs"]
            mod hts_decoder;
            #[path = "HtsDecoderOptions.rs"]
            mod hts_decoder_options;
            #[path = "HtsEncoder.rs"]
            mod hts_encoder;
            #[path = "HtsEncoderOptions.rs"]
            mod hts_encoder_options;
            #[path = "HtsHeader.rs"]
            mod hts_header;
            #[path = "HtsRecord.rs"]
            mod hts_record;
            #[path = "HtsVersion.rs"]
            mod hts_version;
            #[path = "IOUtils.rs"]
            mod io_utils;
            #[path = "Upgradeable.rs"]
            mod upgradeable;

            pub use hts_codec::HtsCodec;
            pub use hts_content_type::HtsContentType;
            pub use hts_decoder::HtsDecoder;
            pub use hts_decoder_options::HtsDecoderOptions;
            pub use hts_encoder::HtsEncoder;
            pub use hts_encoder_options::HtsEncoderOptions;
            pub use hts_header::HtsHeader;
            pub use hts_record::HtsRecord;
            pub use hts_version::HtsVersion;
            pub use io_utils::IOUtils;
            pub use upgradeable::Upgradeable;

            pub mod hapref {
                #[path = "HapRefDecoderOptions.rs"]
                mod hap_ref_decoder_options;
                #[path = "HaploidReferenceCodec.rs"]
                mod haploid_reference_codec;
                #[path = "HaploidReferenceDecoder.rs"]
                mod haploid_reference_decoder;
                #[path = "HaploidReferenceDecoderOptions.rs"]
                mod haploid_reference_decoder_options;
                #[path = "HaploidReferenceEncoder.rs"]
                mod haploid_reference_encoder;
                #[path = "HaploidReferenceEncoderOptions.rs"]
                mod haploid_reference_encoder_options;
                #[path = "HaploidReferenceFormats.rs"]
                mod haploid_reference_formats;

                pub use hap_ref_decoder_options::HapRefDecoderOptions;
                pub use haploid_reference_codec::HaploidReferenceCodec;
                pub use haploid_reference_decoder::HaploidReferenceDecoder;
                pub use haploid_reference_decoder_options::HaploidReferenceDecoderOptions;
                pub use haploid_reference_encoder::HaploidReferenceEncoder;
                pub use haploid_reference_encoder_options::HaploidReferenceEncoderOptions;
                pub use haploid_reference_formats::HaploidReferenceFormats;
            }

            pub mod interval {
                #[path = "HtsInterval.rs"]
                mod hts_interval;
                #[path = "HtsIntervalUtils.rs"]
                mod hts_interval_utils;
                #[path = "HtsQuery.rs"]
                mod hts_query;
                #[path = "HtsQueryInterval.rs"]
                mod hts_query_interval;
                #[path = "HtsQueryRule.rs"]
                mod hts_query_rule;

                pub use hts_interval::HtsInterval;
                pub use hts_interval_utils::{HtsIntervalError, HtsIntervalUtils, HtsLocatable};
                pub use hts_query::{HtsQuery, HtsQueryError, HtsQueryResult};
                pub use hts_query_interval::HtsQueryInterval;
                pub use hts_query_rule::HtsQueryRule;
            }

            pub mod reads {
                #[path = "ReadsBundle.rs"]
                mod reads_bundle;
                #[path = "ReadsCodec.rs"]
                mod reads_codec;
                #[path = "ReadsDecoder.rs"]
                mod reads_decoder;
                #[path = "ReadsDecoderOptions.rs"]
                mod reads_decoder_options;
                #[path = "ReadsEncoder.rs"]
                mod reads_encoder;
                #[path = "ReadsEncoderOptions.rs"]
                mod reads_encoder_options;
                #[path = "ReadsFormats.rs"]
                mod reads_formats;
                #[path = "ReadsQuery.rs"]
                mod reads_query;

                pub use reads_bundle::ReadsBundle;
                pub use reads_codec::ReadsCodec;
                pub use reads_decoder::ReadsDecoder;
                pub use reads_decoder_options::{
                    ChannelTransformer, ReadsDecoderOptions, SeekableByteChannel,
                };
                pub use reads_encoder::ReadsEncoder;
                pub use reads_encoder_options::ReadsEncoderOptions;
                pub use reads_formats::ReadsFormats;
                pub use reads_query::ReadsQuery;
            }

            pub mod registry {
                #[path = "HaploidReferenceResolver.rs"]
                mod haploid_reference_resolver;
                #[path = "HtsCodecRegistry.rs"]
                mod hts_codec_registry;
                #[path = "HtsCodecResolver.rs"]
                mod hts_codec_resolver;
                #[path = "HtsDefaultRegistry.rs"]
                mod hts_default_registry;
                #[path = "ReadsResolver.rs"]
                mod reads_resolver;
                #[path = "VariantsResolver.rs"]
                mod variants_resolver;

                pub use haploid_reference_resolver::HaploidReferenceResolver;
                pub use hts_codec_registry::{HtsCodecRegistry, RegisteredCodec};
                pub use hts_codec_resolver::HtsCodecResolver;
                pub use hts_default_registry::HtsDefaultRegistry;
                pub use reads_resolver::ReadsResolver;
                pub use variants_resolver::VariantsResolver;
            }

            pub mod variants {
                #[path = "VariantsBundle.rs"]
                mod variants_bundle;
                #[path = "VariantsCodec.rs"]
                mod variants_codec;
                #[path = "VariantsDecoder.rs"]
                mod variants_decoder;
                #[path = "VariantsDecoderOptions.rs"]
                mod variants_decoder_options;
                #[path = "VariantsEncoder.rs"]
                mod variants_encoder;
                #[path = "VariantsEncoderOptions.rs"]
                mod variants_encoder_options;
                #[path = "VariantsFormats.rs"]
                mod variants_formats;

                pub use variants_bundle::VariantsBundle;
                pub use variants_codec::VariantsCodec;
                pub use variants_decoder::VariantsDecoder;
                pub use variants_decoder_options::VariantsDecoderOptions;
                pub use variants_encoder::VariantsEncoder;
                pub use variants_encoder_options::VariantsEncoderOptions;
                pub use variants_formats::VariantsFormats;
            }
        }
    }

    pub mod io {
        #[path = "AsyncWriterPool.rs"]
        mod async_writer_pool;
        #[path = "HtsPath.rs"]
        mod hts_path;
        #[path = "IOPath.rs"]
        mod io_path;
        #[path = "Writer.rs"]
        mod writer;

        pub use async_writer_pool::{AsyncWriterPool, PooledWriter, WriterQueue};
        pub use hts_path::{GcsFileAttributes, HtsPath, HtsPathError};
        pub use io_path::IOPath;
        pub use writer::{Writer, WriterError};
    }

    pub mod samtools {
        #[path = "AbstractBAMFileIndex.rs"]
        mod abstract_bam_file_index;
        #[path = "AbstractSAMHeaderRecord.rs"]
        mod abstract_sam_header_record;
        #[path = "AlignmentBlock.rs"]
        mod alignment_block;
        #[path = "AsyncSAMFileWriter.rs"]
        mod async_sam_file_writer;
        #[path = "BamConverter.rs"]
        mod bam_converter;
        #[path = "BAMFileConstants.rs"]
        mod bam_file_constants;
        #[path = "BamFileIoUtils.rs"]
        mod bam_file_io_utils;
        #[path = "BAMFileReader.rs"]
        mod bam_file_reader;
        #[path = "BAMFileSpan.rs"]
        mod bam_file_span;
        #[path = "BAMFileWriter.rs"]
        mod bam_file_writer;
        #[path = "BAMIndex.rs"]
        mod bam_index;
        #[path = "BAMIndexContent.rs"]
        mod bam_index_content;
        #[path = "BAMIndexMerger.rs"]
        mod bam_index_merger;
        #[path = "BAMIndexMetaData.rs"]
        mod bam_index_meta_data;
        #[path = "BamIndexValidator.rs"]
        mod bam_index_validator;
        #[path = "BAMIndexWriter.rs"]
        mod bam_index_writer;
        #[path = "BAMIndexer.rs"]
        mod bam_indexer;
        #[path = "BAMIteratorFilter.rs"]
        mod bam_iterator_filter;
        #[path = "BAMQueryMultipleIntervalsIteratorFilter.rs"]
        mod bam_query_multiple_intervals_iterator_filter;
        #[path = "BAMRecord.rs"]
        mod bam_record;
        #[path = "BAMRecordCodec.rs"]
        mod bam_record_codec;
        #[path = "BAMStartingAtIteratorFilter.rs"]
        mod bam_starting_at_iterator_filter;
        #[path = "BAMStreamWriter.rs"]
        mod bam_stream_writer;
        #[path = "BAMSBIIndexer.rs"]
        mod bamsbi_indexer;
        #[path = "Bin.rs"]
        mod bin;
        #[path = "BinList.rs"]
        mod bin_list;
        #[path = "BinWithOffset.rs"]
        mod bin_with_offset;
        #[path = "BinaryBAMIndexWriter.rs"]
        mod binary_bam_index_writer;
        #[path = "BinaryCigarCodec.rs"]
        mod binary_cigar_codec;
        #[path = "BinaryTagCodec.rs"]
        mod binary_tag_codec;
        #[path = "BinningIndexBuilder.rs"]
        mod binning_index_builder;
        #[path = "BinningIndexContent.rs"]
        mod binning_index_content;
        #[path = "BrowseableBAMIndex.rs"]
        mod browseable_bam_index;
        #[path = "CachingBAMFileIndex.rs"]
        mod caching_bam_file_index;
        #[path = "CachingBamFileIndexOptimizedForMerging.rs"]
        mod caching_bam_file_index_optimized_for_merging;
        #[path = "ChainedDownsamplingIterator.rs"]
        mod chained_downsampling_iterator;
        #[path = "Chunk.rs"]
        mod chunk;
        #[path = "Cigar.rs"]
        mod cigar;
        #[path = "CigarElement.rs"]
        mod cigar_element;
        #[path = "CigarOperator.rs"]
        mod cigar_operator;
        #[path = "ComparableSamRecordIterator.rs"]
        mod comparable_sam_record_iterator;
        #[path = "CompressedIndexFileBuffer.rs"]
        mod compressed_index_file_buffer;
        #[path = "ConstantMemoryDownsamplingIterator.rs"]
        mod constant_memory_downsampling_iterator;
        #[path = "CoordinateSortedPairInfoMap.rs"]
        mod coordinate_sorted_pair_info_map;
        #[path = "CRAMAhead.rs"]
        mod cram_ahead;
        #[path = "CRAMContainerStreamWriter.rs"]
        mod cram_container_stream_writer;
        #[path = "CRAMFileReader.rs"]
        mod cram_file_reader;
        #[path = "CRAMFileWriter.rs"]
        mod cram_file_writer;
        #[path = "CRAMIndexer.rs"]
        mod cram_indexer;
        #[path = "CRAMIterator.rs"]
        mod cram_iterator;
        #[path = "CRAMBAIIndexer.rs"]
        mod crambai_indexer;
        #[path = "CRAMCRAIIndexer.rs"]
        mod cramcrai_indexer;
        #[path = "CSIIndex.rs"]
        mod csi_index;
        #[path = "CustomReaderFactory.rs"]
        mod custom_reader_factory;
        #[path = "DefaultSAMRecordFactory.rs"]
        mod default_sam_record_factory;
        #[path = "Defaults.rs"]
        mod defaults;
        #[path = "DiskBasedBAMFileIndex.rs"]
        mod disk_based_bam_file_index;
        #[path = "DownsamplingIterator.rs"]
        mod downsampling_iterator;
        #[path = "DownsamplingIteratorFactory.rs"]
        mod downsampling_iterator_factory;
        #[path = "DuplicateScoringStrategy.rs"]
        mod duplicate_scoring_strategy;
        #[path = "DuplicateSet.rs"]
        mod duplicate_set;
        #[path = "DuplicateSetIterator.rs"]
        mod duplicate_set_iterator;
        #[path = "FileTruncatedException.rs"]
        mod file_truncated_exception;
        #[path = "GenomicIndexUtil.rs"]
        mod genomic_index_util;
        #[path = "HighAccuracyDownsamplingIterator.rs"]
        mod high_accuracy_downsampling_iterator;
        #[path = "HtsgetBAMFileReader.rs"]
        mod htsget_bam_file_reader;
        #[path = "IndexFileBuffer.rs"]
        mod index_file_buffer;
        #[path = "IndexFileBufferFactory.rs"]
        mod index_file_buffer_factory;
        #[path = "IndexMerger.rs"]
        mod index_merger;
        #[path = "IndexStreamBuffer.rs"]
        mod index_stream_buffer;
        #[path = "LinearIndex.rs"]
        mod linear_index;
        #[path = "MemoryMappedFileBuffer.rs"]
        mod memory_mapped_file_buffer;
        #[path = "MergingSamRecordIterator.rs"]
        mod merging_sam_record_iterator;
        #[path = "NotPrimarySkippingIterator.rs"]
        mod not_primary_skipping_iterator;
        #[path = "QueryInterval.rs"]
        mod query_interval;
        #[path = "RandomAccessFileBuffer.rs"]
        mod random_access_file_buffer;
        #[path = "ReservedTagConstants.rs"]
        mod reserved_tag_constants;
        #[path = "SAMBinaryTagAndUnsignedArrayValue.rs"]
        mod sam_binary_tag_and_unsigned_array_value;
        #[path = "SAMBinaryTagAndValue.rs"]
        mod sam_binary_tag_and_value;
        #[path = "SAMException.rs"]
        mod sam_exception;
        #[path = "SAMFileHeader.rs"]
        mod sam_file_header;
        #[path = "SamFileHeaderMerger.rs"]
        mod sam_file_header_merger;
        #[path = "SAMFileSource.rs"]
        mod sam_file_source;
        #[path = "SAMFileSpan.rs"]
        mod sam_file_span;
        #[path = "SamFileValidator.rs"]
        mod sam_file_validator;
        #[path = "SAMFileWriter.rs"]
        mod sam_file_writer;
        #[path = "SAMFileWriterFactory.rs"]
        mod sam_file_writer_factory;
        #[path = "SAMFileWriterImpl.rs"]
        mod sam_file_writer_impl;
        #[path = "SamFiles.rs"]
        mod sam_files;
        #[path = "SAMFlag.rs"]
        mod sam_flag;
        #[path = "SamFlagField.rs"]
        mod sam_flag_field;
        #[path = "SAMFormatException.rs"]
        mod sam_format_exception;
        #[path = "SAMHeaderRecordComparator.rs"]
        mod sam_header_record_comparator;
        #[path = "SamIndexes.rs"]
        mod sam_indexes;
        #[path = "SamInputResource.rs"]
        mod sam_input_resource;
        #[path = "SAMLineParser.rs"]
        mod sam_line_parser;
        #[path = "SamPairUtil.rs"]
        mod sam_pair_util;
        #[path = "SAMProgramRecord.rs"]
        mod sam_program_record;
        #[path = "SAMReadGroupRecord.rs"]
        mod sam_read_group_record;
        #[path = "SamReader.rs"]
        mod sam_reader;
        #[path = "SamReaderFactory.rs"]
        mod sam_reader_factory;
        #[path = "SAMRecord.rs"]
        mod sam_record;
        #[path = "SAMRecordComparator.rs"]
        mod sam_record_comparator;
        #[path = "SAMRecordCoordinateComparator.rs"]
        mod sam_record_coordinate_comparator;
        #[path = "SAMRecordDuplicateComparator.rs"]
        mod sam_record_duplicate_comparator;
        #[path = "SAMRecordFactory.rs"]
        mod sam_record_factory;
        #[path = "SAMRecordIterator.rs"]
        mod sam_record_iterator;
        #[path = "SAMRecordQueryHashComparator.rs"]
        mod sam_record_query_hash_comparator;
        #[path = "SAMRecordQueryNameComparator.rs"]
        mod sam_record_query_name_comparator;
        #[path = "SAMRecordSetBuilder.rs"]
        mod sam_record_set_builder;
        #[path = "SAMSequenceDictionary.rs"]
        mod sam_sequence_dictionary;
        #[path = "SAMSequenceDictionaryCodec.rs"]
        mod sam_sequence_dictionary_codec;
        #[path = "SAMSequenceRecord.rs"]
        mod sam_sequence_record;
        #[path = "SAMSortOrderChecker.rs"]
        mod sam_sort_order_checker;
        #[path = "SamStreams.rs"]
        mod sam_streams;
        #[path = "SAMTag.rs"]
        mod sam_tag;
        #[path = "SAMTagUtil.rs"]
        mod sam_tag_util;
        #[path = "SAMTestUtil.rs"]
        mod sam_test_util;
        #[path = "SAMTextHeaderCodec.rs"]
        mod sam_text_header_codec;
        #[path = "SAMTextReader.rs"]
        mod sam_text_reader;
        #[path = "SAMTextWriter.rs"]
        mod sam_text_writer;
        #[path = "SAMUtils.rs"]
        mod sam_utils;
        #[path = "SAMValidationError.rs"]
        mod sam_validation_error;
        #[path = "SBIIndex.rs"]
        mod sbi_index;
        #[path = "SBIIndexMerger.rs"]
        mod sbi_index_merger;
        #[path = "SBIIndexWriter.rs"]
        mod sbi_index_writer;
        #[path = "SecondaryAlignmentSkippingIterator.rs"]
        mod secondary_alignment_skipping_iterator;
        #[path = "SecondaryOrSupplementarySkippingIterator.rs"]
        mod secondary_or_supplementary_skipping_iterator;
        #[path = "SparseBamQuery.rs"]
        mod sparse_bam_query;
        #[path = "SQTagUtil.rs"]
        mod sq_tag_util;
        #[path = "StreamInflatingIndexingOutputStream.rs"]
        mod stream_inflating_indexing_output_stream;
        #[path = "TagValueAndUnsignedArrayFlag.rs"]
        mod tag_value_and_unsigned_array_flag;
        #[cfg(test)]
        mod tests;
        #[path = "TextCigarCodec.rs"]
        mod text_cigar_codec;
        #[path = "TextTagCodec.rs"]
        mod text_tag_codec;
        #[path = "TextualBAMIndexWriter.rs"]
        mod textual_bam_index_writer;
        #[path = "ValidationStringency.rs"]
        mod validation_stringency;

        pub use abstract_bam_file_index::AbstractBAMFileIndex;
        pub use abstract_sam_header_record::AbstractSAMHeaderRecord;
        pub use alignment_block::AlignmentBlock;
        pub use async_sam_file_writer::AsyncSAMFileWriter;
        pub use bam_converter::BamConverter;
        pub use bam_file_constants::BAMFileConstants;
        pub use bam_file_io_utils::BamFileIoUtils;
        pub use bam_file_reader::{
            BAMFileIterator, BAMFileReader, BAMFileReaderError, BAMIndexType, BAMReaderIndex,
            BAMReaderType, RecordBatch,
        };
        pub use bam_file_span::BAMFileSpan;
        pub use bam_file_writer::{BAMFileWriter, BAMOutput};
        pub use bam_index::{BAMIndex, BAMIndexError};
        pub use bam_index_content::BAMIndexContent;
        pub use bam_index_merger::{BAMIndexMergeSource, BAMIndexMerger};
        pub use bam_index_meta_data::BAMIndexMetaData;
        pub use bam_index_validator::{BamIndexValidator, IndexValidationStringency};
        pub use bam_index_writer::BAMIndexWriter;
        pub use bam_indexer::{BAMIndexInput, BAMIndexer, SharedBAMFileSpan};
        pub use bam_iterator_filter::{
            BAMIteratorFilter, FilteringIteratorState, IntervalComparison,
        };
        pub use bam_query_multiple_intervals_iterator_filter::BAMQueryMultipleIntervalsIteratorFilter;
        pub use bam_record::{BAMRecord, BAMRecordError};
        pub use bam_record_codec::{BAMRecordCodec, SpillWarning};
        pub use bam_starting_at_iterator_filter::BAMStartingAtIteratorFilter;
        pub use bam_stream_writer::{BAMStreamWriter, BAMStreamWriterError};
        pub use bamsbi_indexer::BAMSBIIndexer;
        pub use bin::Bin;
        pub use bin_list::{BinIteratorError, BinList};
        pub use bin_with_offset::BinWithOffset;
        pub use binary_bam_index_writer::BinaryBAMIndexWriter;
        pub use binary_cigar_codec::{BinaryCigarCodec, ByteOrder};
        pub use binary_tag_codec::{BinaryTagCodec, SAMTagCodecError};
        pub use binning_index_builder::{BinningIndexBuilder, FeatureToBeIndexed};
        pub use binning_index_content::{
            BinningIndexContent, BinningIndexContentBinIterator, BinningIndexContentBinList,
        };
        pub use browseable_bam_index::BrowseableBAMIndex;
        pub use caching_bam_file_index::CachingBAMFileIndex;
        pub use caching_bam_file_index_optimized_for_merging::CachingBamFileIndexOptimizedForMerging;
        pub use chained_downsampling_iterator::ChainedDownsamplingIterator;
        pub use chunk::Chunk;
        pub use cigar::Cigar;
        pub use cigar_element::CigarElement;
        pub use cigar_operator::CigarOperator;
        pub use comparable_sam_record_iterator::ComparableSamRecordIterator;
        pub use compressed_index_file_buffer::CompressedIndexFileBuffer;
        pub use constant_memory_downsampling_iterator::ConstantMemoryDownsamplingIterator;
        pub use coordinate_sorted_pair_info_map::{
            CoordinateSortedPairInfoMap, PairInfoCodec, PairInfoIterator, PairInfoMapError,
            PairInfoOrder,
        };
        pub use cram_container_stream_writer::CRAMContainerStreamWriter;
        pub use cram_file_reader::{CRAMFileReader, CRAMIntervalIterator};
        pub use cram_file_writer::{CRAMFileWriter, CRAMOutput};
        pub use cram_indexer::CRAMIndexer;
        pub use cram_iterator::CRAMIterator;
        pub use crambai_indexer::CRAMBAIIndexer;
        pub use cramcrai_indexer::CRAMCRAIIndexer;
        pub use csi_index::{CSIIndex, CSIIndexBinList, CSIIndexContent};
        pub use custom_reader_factory::{CustomReaderFactory, ICustomReaderFactory};
        pub use default_sam_record_factory::DefaultSAMRecordFactory;
        pub use defaults::{DefaultSettings, DefaultValue, Defaults};
        pub use disk_based_bam_file_index::DiskBasedBAMFileIndex;
        pub use downsampling_iterator::DownsamplingIterator;
        pub use downsampling_iterator_factory::{
            DownsamplingIteratorFactory, DownsamplingStrategy, ReaderDownsamplingIterator,
        };
        pub use duplicate_scoring_strategy::{DuplicateScoringStrategy, ScoringStrategy};
        pub use duplicate_set::DuplicateSet;
        pub use duplicate_set_iterator::{
            DuplicateSetInput, DuplicateSetIterator, DuplicateSetIteratorError,
        };
        pub use file_truncated_exception::FileTruncatedException;
        pub use genomic_index_util::{CandidateBins, GenomicIndexUtil};
        pub(crate) use high_accuracy_downsampling_iterator::traversal_order as java_string_hash_order;
        pub use high_accuracy_downsampling_iterator::HighAccuracyDownsamplingIterator;
        pub use htsget_bam_file_reader::{
            HtsgetBAMFileReader, HtsgetBAMQueryMultipleIntervalsIteratorFilter,
        };
        pub use index_file_buffer::IndexFileBuffer;
        pub use index_file_buffer_factory::IndexFileBufferFactory;
        pub use index_merger::IndexMerger;
        pub use index_stream_buffer::IndexStreamBuffer;
        pub use linear_index::LinearIndex;
        pub use memory_mapped_file_buffer::MemoryMappedFileBuffer;
        pub use merging_sam_record_iterator::MergingSamRecordIterator;
        pub use not_primary_skipping_iterator::NotPrimarySkippingIterator;
        pub use query_interval::QueryInterval;
        pub use random_access_file_buffer::RandomAccessFileBuffer;
        pub use reserved_tag_constants::ReservedTagConstants;
        pub use sam_binary_tag_and_unsigned_array_value::SAMBinaryTagAndUnsignedArrayValue;
        pub use sam_binary_tag_and_value::{SAMBinaryTagAndValue, SAMTagArray, SAMTagValue};
        pub use sam_exception::SAMException;
        pub use sam_file_header::{GroupOrder, PgIdGenerator, SAMFileHeader, SortOrder};
        pub use sam_file_header_merger::{SamFileHeaderMerger, SamMergeError};
        pub use sam_file_source::SAMFileSource;
        pub use sam_file_span::SAMFileSpan;
        pub use sam_file_validator::{
            SamFileValidationFailure, SamFileValidator, SamValidationHooks, ValidationMetrics,
        };
        pub use sam_file_writer::{SAMFileWriter, SAMWriterError};
        pub use sam_file_writer_factory::{FactorySAMFileWriter, SAMFileWriterFactory};
        pub use sam_file_writer_impl::{SAMFileWriterImpl, SAMWriterSink};
        pub use sam_files::SamFiles;
        pub use sam_flag::SAMFlag;
        pub use sam_flag_field::{SamFlagField, SamFlagFieldError};
        pub use sam_format_exception::SAMFormatException;
        pub use sam_header_record_comparator::SAMHeaderRecordComparator;
        pub use sam_indexes::SamIndexes;
        pub use sam_input_resource::{InputResource, InputResourceType, SamInputResource};
        pub use sam_line_parser::{SAMLineError, SAMLineParser};
        pub use sam_pair_util::{PairOrientation, SamPairError, SamPairUtil, SetMateInfoIterator};
        pub use sam_program_record::SAMProgramRecord;
        pub use sam_read_group_record::{PlatformValue, SAMReadGroupRecord};
        pub use sam_reader::{
            CompactReadEnd, FragmentReadEndIterator, PrimitiveSamReader,
            PrimitiveSamReaderToSamReaderAdapter, ProgramReadEndIterator, ReadEndInput,
            ReadEndIterator, ReadQualityInput, ReadQualityIterator, ReaderImplementation,
            SamReadIterator, SamReader, SamReaderError, SamReaderIndexing, SamReaderType,
        };
        #[doc(hidden)]
        pub use sam_reader::{MetricAlignment, MetricQualityView};
        pub use sam_reader_factory::{
            FactorySamReader, SamReaderFactory, SamReaderFactoryError, SamReaderFactoryOption,
        };
        #[doc(hidden)]
        pub use sam_record::BAMProgramEditor;
        pub(crate) use sam_record::{PackedCigar, RecordBytes};
        pub use sam_record::{
            PackedRecords, RecordUnpacker, SAMAttributeError, SAMAttributeKey, SAMRecord,
            SAMRecordAttributes, SAMRecordBuffer, SAMRecordBufferMut, SAMRecordError,
            SAMTagAndValue,
        };
        pub use sam_record_comparator::SAMRecordComparator;
        pub use sam_record_coordinate_comparator::SAMRecordCoordinateComparator;
        pub use sam_record_duplicate_comparator::SAMRecordDuplicateComparator;
        pub use sam_record_factory::SAMRecordFactory;
        pub use sam_record_iterator::{AssertingIterator, SAMRecordIterator};
        pub use sam_record_query_hash_comparator::SAMRecordQueryHashComparator;
        pub use sam_record_query_name_comparator::SAMRecordQueryNameComparator;
        pub use sam_record_set_builder::{
            BuilderRecord, SAMRecordSetBuilder, SAMRecordSetError, SAMRecordSetIterator,
            SAMRecordSetReader,
        };
        pub use sam_sequence_dictionary::SAMSequenceDictionary;
        pub use sam_sequence_dictionary_codec::SAMSequenceDictionaryCodec;
        pub use sam_sequence_record::SAMSequenceRecord;
        pub use sam_sort_order_checker::SAMSortOrderChecker;
        pub use sam_streams::SamStreams;
        pub use sam_tag::SAMTag;
        pub use sam_tag_util::SAMTagUtil;
        pub use sam_test_util::{SAMTestError, SAMTestUtil, SanityCheckFailedException};
        pub use sam_text_header_codec::{SAMHeaderError, SAMTextHeaderCodec};
        pub use sam_text_reader::{SAMTextReader, SAMTextRecordIterator};
        pub use sam_text_writer::{SAMTextOutput, SAMTextWriter};
        pub use sam_utils::{SAMUtils, SAMUtilsError};
        pub use sam_validation_error::{
            SAMValidationError, Severity as SAMValidationErrorSeverity,
            Type as SAMValidationErrorType,
        };
        pub use sbi_index::{SBIIndex, SBIIndexHeader};
        pub use sbi_index_merger::SBIIndexMerger;
        pub use sbi_index_writer::SBIIndexWriter;
        pub use secondary_alignment_skipping_iterator::SecondaryAlignmentSkippingIterator;
        pub use secondary_or_supplementary_skipping_iterator::SecondaryOrSupplementarySkippingIterator;
        pub use sq_tag_util::{SQBase, SQTagUtil};
        pub use stream_inflating_indexing_output_stream::{
            Indexer, StreamInflatingIndexingOutputStream,
        };
        pub use tag_value_and_unsigned_array_flag::TagValueAndUnsignedArrayFlag;
        pub use text_cigar_codec::TextCigarCodec;
        pub use text_tag_codec::{DecodedTag, TextTagCodec};
        pub use textual_bam_index_writer::TextualBAMIndexWriter;
        pub use validation_stringency::ValidationStringency;

        pub mod apps {
            #[path = "TimeChannel.rs"]
            mod time_channel;
            #[path = "TimeRandomAccessFile.rs"]
            mod time_random_access_file;

            pub use time_channel::TimeChannel;
            pub use time_random_access_file::TimeRandomAccessFile;
        }

        pub mod cram {
            #[path = "BAIEntry.rs"]
            mod bai_entry;
            #[path = "CRAIEntry.rs"]
            mod crai_entry;
            #[path = "CRAIIndex.rs"]
            mod crai_index;
            #[path = "CRAIIndexMerger.rs"]
            mod crai_index_merger;
            #[path = "CramComparison.rs"]
            mod cram_comparison;
            #[path = "CramConverter.rs"]
            mod cram_converter;
            #[path = "CRAMException.rs"]
            mod cram_exception;
            #[path = "CramStats.rs"]
            mod cram_stats;
            pub(crate) mod thrown;

            pub use bai_entry::BAIEntry;
            pub use crai_entry::CRAIEntry;
            pub use crai_index::CRAIIndex;
            pub use crai_index_merger::CRAIIndexMerger;
            pub use cram_comparison::CramComparison;
            pub(super) use cram_converter::copy_header;
            pub use cram_converter::CramConverter;
            pub use cram_exception::CRAMException;
            pub use cram_stats::CramStats;
            pub(super) use cram_stats::{grouped, ratio};

            pub mod build {
                #[path = "CompressionHeaderFactory.rs"]
                mod compression_header_factory;
                #[path = "ContainerFactory.rs"]
                mod container_factory;
                #[path = "ContainerJob.rs"]
                mod container_job;
                #[path = "ContainerPool.rs"]
                mod container_pool;
                #[path = "CramContainerHeaderIterator.rs"]
                mod cram_container_header_iterator;
                #[path = "CramContainerIterator.rs"]
                mod cram_container_iterator;
                #[path = "CramIO.rs"]
                mod cram_io;
                #[path = "CRAMReferenceRegion.rs"]
                mod cram_reference_region;
                #[path = "CramSpanContainerIterator.rs"]
                mod cram_span_container_iterator;
                #[path = "SliceFactory.rs"]
                mod slice_factory;
                #[path = "Utils.rs"]
                mod utils;

                pub use compression_header_factory::{ByteSizeRange, CompressionHeaderFactory};
                pub use container_factory::ContainerFactory;
                #[cfg(test)]
                pub(crate) use container_pool::{old_sequences, Habits};
                pub(crate) use container_pool::{Added, ContainerPool, Incoming};
                pub use cram_container_header_iterator::CramContainerHeaderIterator;
                pub use cram_container_iterator::CramContainerIterator;
                pub use cram_io::CramIO;
                pub(crate) use cram_reference_region::CRAMReferenceCache;
                pub use cram_reference_region::CRAMReferenceRegion;
                pub use cram_span_container_iterator::CramSpanContainerIterator;
                pub use slice_factory::{SliceFactory, SliceRecordList};
                pub use utils::Utils;
            }

            pub mod common {
                #[path = "CRAMVersion.rs"]
                mod cram_version;
                #[path = "CramVersions.rs"]
                mod cram_versions;
                #[path = "MutableInt.rs"]
                mod mutable_int;

                pub use cram_version::{CRAMVersion, CRAMVersionError};
                pub use cram_versions::CramVersions;
                pub use mutable_int::MutableInt;
            }

            pub mod compression {
                #[path = "BZIP2ExternalCompressor.rs"]
                mod bzip2_external_compressor;
                #[path = "CompressionUtils.rs"]
                mod compression_utils;
                #[path = "ExternalCompressor.rs"]
                mod external_compressor;
                #[path = "GZIPExternalCompressor.rs"]
                mod gzip_external_compressor;
                #[path = "LZMAExternalCompressor.rs"]
                mod lzma_external_compressor;
                #[path = "RANS4x8ExternalCompressor.rs"]
                mod rans4x8_external_compressor;
                #[path = "RANSNx16ExternalCompressor.rs"]
                mod rans_nx16_external_compressor;
                #[path = "RAWExternalCompressor.rs"]
                mod raw_external_compressor;
                #[path = "TrialCompressor.rs"]
                mod trial_compressor;

                pub use bzip2_external_compressor::BZIP2ExternalCompressor;
                pub use compression_utils::CompressionUtils;
                pub(crate) use external_compressor::CompressionPlan;
                pub use external_compressor::ExternalCompressor;
                pub use gzip_external_compressor::GZIPExternalCompressor;
                pub use lzma_external_compressor::LZMAExternalCompressor;
                pub use rans4x8_external_compressor::RANS4x8ExternalCompressor;
                pub use rans_nx16_external_compressor::RANSNx16ExternalCompressor;
                pub use raw_external_compressor::RAWExternalCompressor;
                pub use trial_compressor::TrialCompressor;

                pub mod fqzcomp {
                    #[path = "FQZCompDecode.rs"]
                    mod fqz_comp_decode;
                    #[path = "FQZCompEncode.rs"]
                    mod fqz_comp_encode;
                    #[path = "FQZCompExternalCompressor.rs"]
                    mod fqz_comp_external_compressor;
                    #[path = "FQZGlobalFlags.rs"]
                    mod fqz_global_flags;
                    #[path = "FQZModels.rs"]
                    mod fqz_models;
                    #[path = "FQZParam.rs"]
                    mod fqz_param;
                    #[path = "FQZParams.rs"]
                    mod fqz_params;
                    #[path = "FQZState.rs"]
                    mod fqz_state;
                    #[path = "FQZUtils.rs"]
                    mod fqz_utils;

                    pub use fqz_comp_decode::FQZCompDecode;
                    pub use fqz_comp_encode::FQZCompEncode;
                    pub use fqz_comp_external_compressor::FQZCompExternalCompressor;
                    pub use fqz_global_flags::FQZGlobalFlags;
                    pub use fqz_models::FQZModels;
                    pub use fqz_param::FQZParam;
                    pub use fqz_params::FQZParams;
                    pub use fqz_state::FQZState;
                    pub use fqz_utils::FQZUtils;
                }

                pub mod nametokenisation {
                    #[path = "NameTokenisationDecode.rs"]
                    mod name_tokenisation_decode;
                    #[path = "NameTokenisationEncode.rs"]
                    mod name_tokenisation_encode;
                    #[path = "NameTokeniserExternalCompressor.rs"]
                    mod name_tokeniser_external_compressor;
                    #[path = "TokenStreams.rs"]
                    mod token_streams;

                    pub use name_tokenisation_decode::NameTokenisationDecode;
                    pub use name_tokenisation_encode::NameTokenisationEncode;
                    pub use name_tokeniser_external_compressor::NameTokeniserExternalCompressor;
                    pub use token_streams::TokenStreams;

                    pub mod tokens {
                        #[path = "EncodeToken.rs"]
                        mod encode_token;

                        pub use encode_token::{DupOrDiffToken, EncodeToken, EndToken};
                    }
                }

                pub mod range {
                    #[path = "ByteModel.rs"]
                    mod byte_model;
                    #[path = "Constants.rs"]
                    mod constants;
                    #[path = "RangeCoder.rs"]
                    mod range_coder;
                    #[path = "RangeDecode.rs"]
                    mod range_decode;
                    #[path = "RangeEncode.rs"]
                    mod range_encode;
                    #[path = "RangeExternalCompressor.rs"]
                    mod range_external_compressor;
                    #[path = "RangeParams.rs"]
                    mod range_params;

                    pub use byte_model::ByteModel;
                    pub use constants::Constants;
                    pub use range_coder::RangeCoder;
                    pub use range_decode::RangeDecode;
                    pub use range_encode::RangeEncode;
                    pub use range_external_compressor::RangeExternalCompressor;
                    pub use range_params::{RangeOrder, RangeParams};
                }

                pub mod rans {
                    #[path = "Constants.rs"]
                    mod constants;
                    #[path = "RANS4x8Decode.rs"]
                    mod rans4x8_decode;
                    #[path = "RANS4x8Encode.rs"]
                    mod rans4x8_encode;
                    #[path = "RANS4x8Params.rs"]
                    mod rans4x8_params;
                    #[path = "RANSDecode.rs"]
                    mod rans_decode;
                    #[path = "RANSDecodingSymbol.rs"]
                    mod rans_decoding_symbol;
                    #[path = "RANSEncode.rs"]
                    mod rans_encode;
                    #[path = "RANSEncodingSymbol.rs"]
                    mod rans_encoding_symbol;
                    #[path = "RANSNx16Decode.rs"]
                    mod rans_nx16_decode;
                    #[path = "RANSNx16Encode.rs"]
                    mod rans_nx16_encode;
                    #[path = "RANSNx16Params.rs"]
                    mod rans_nx16_params;
                    #[path = "RANSParams.rs"]
                    mod rans_params;
                    #[path = "Utils.rs"]
                    mod utils;

                    pub use constants::Constants;
                    pub use rans4x8_decode::RANS4x8Decode;
                    pub use rans4x8_encode::RANS4x8Encode;
                    pub use rans4x8_params::RANS4x8Params;
                    pub use rans_decode::RANSDecode;
                    pub use rans_decoding_symbol::RANSDecodingSymbol;
                    pub use rans_encode::RANSEncode;
                    pub use rans_encoding_symbol::RANSEncodingSymbol;
                    pub use rans_nx16_decode::RANSNx16Decode;
                    pub use rans_nx16_encode::RANSNx16Encode;
                    pub use rans_nx16_params::RANSNx16Params;
                    pub use rans_params::{RANSOrder, RANSParams};
                    pub use utils::Utils;
                }
            }

            pub mod digest {
                #[path = "AbstractSerialDigest.rs"]
                mod abstract_serial_digest;
                #[path = "ByteSumCombine.rs"]
                mod byte_sum_combine;
                #[path = "Combine.rs"]
                mod combine;
                #[path = "ContentDigests.rs"]
                mod content_digests;
                #[path = "Crc32Hasher.rs"]
                mod crc32_hasher;
                #[path = "IntegerSumCombine.rs"]
                mod integer_sum_combine;
                #[path = "MessageDigestHasher.rs"]
                mod message_digest_hasher;
                #[path = "SERIES.rs"]
                mod series;

                pub use abstract_serial_digest::AbstractSerialDigest;
                pub use byte_sum_combine::ByteSumCombine;
                pub use combine::Combine;
                pub use content_digests::{ContentDigests, KNOWN_DIGESTS};
                pub use crc32_hasher::Crc32Hasher;
                pub use integer_sum_combine::IntegerSumCombine;
                pub use message_digest_hasher::MessageDigestHasher;
                pub use series::SERIES;
            }

            pub mod encoding {
                #[path = "ByteArrayLenCodec.rs"]
                mod byte_array_len_codec;
                #[path = "ByteArrayLenEncoding.rs"]
                mod byte_array_len_encoding;
                #[path = "CRAMCodec.rs"]
                mod cram_codec;
                #[path = "CRAMEncoding.rs"]
                mod cram_encoding;
                #[path = "EncodingFactory.rs"]
                mod encoding_factory;

                pub use byte_array_len_codec::ByteArrayLenCodec;
                pub use byte_array_len_encoding::ByteArrayLenEncoding;
                pub use cram_codec::CRAMCodec;
                pub use cram_encoding::{CRAMEncoding, EncodingStream};
                pub use encoding_factory::{
                    EncodingFactory, FactoryCodec, FactoryEncoding, FactoryReadStreams,
                    FactoryValue, FactoryWriteStreams,
                };

                pub mod core {
                    #[path = "BetaIntegerCodec.rs"]
                    mod beta_integer_codec;
                    #[path = "BetaIntegerEncoding.rs"]
                    mod beta_integer_encoding;
                    #[path = "CanonicalHuffmanByteCodec.rs"]
                    mod canonical_huffman_byte_codec;
                    #[path = "CanonicalHuffmanByteEncoding.rs"]
                    mod canonical_huffman_byte_encoding;
                    #[path = "CanonicalHuffmanIntegerCodec.rs"]
                    mod canonical_huffman_integer_codec;
                    #[path = "CanonicalHuffmanIntegerEncoding.rs"]
                    mod canonical_huffman_integer_encoding;
                    #[path = "CoreCodec.rs"]
                    mod core_codec;
                    #[path = "GammaIntegerCodec.rs"]
                    mod gamma_integer_codec;
                    #[path = "GammaIntegerEncoding.rs"]
                    mod gamma_integer_encoding;
                    #[path = "SubexponentialIntegerCodec.rs"]
                    mod subexponential_integer_codec;
                    #[path = "SubexponentialIntegerEncoding.rs"]
                    mod subexponential_integer_encoding;

                    pub use beta_integer_codec::BetaIntegerCodec;
                    pub use beta_integer_encoding::BetaIntegerEncoding;
                    pub use canonical_huffman_byte_codec::CanonicalHuffmanByteCodec;
                    pub use canonical_huffman_byte_encoding::CanonicalHuffmanByteEncoding;
                    pub use canonical_huffman_integer_codec::CanonicalHuffmanIntegerCodec;
                    pub use canonical_huffman_integer_encoding::CanonicalHuffmanIntegerEncoding;
                    pub use core_codec::CoreCodec;
                    pub use gamma_integer_codec::GammaIntegerCodec;
                    pub use gamma_integer_encoding::GammaIntegerEncoding;
                    pub use subexponential_integer_codec::SubexponentialIntegerCodec;
                    pub use subexponential_integer_encoding::SubexponentialIntegerEncoding;

                    pub mod experimental {
                        #[path = "ExperimentalCodec.rs"]
                        mod experimental_codec;
                        #[path = "ExperimentalEncoding.rs"]
                        mod experimental_encoding;
                        #[path = "GolombIntegerCodec.rs"]
                        mod golomb_integer_codec;
                        #[path = "GolombIntegerEncoding.rs"]
                        mod golomb_integer_encoding;
                        #[path = "GolombLongCodec.rs"]
                        mod golomb_long_codec;
                        #[path = "GolombLongEncoding.rs"]
                        mod golomb_long_encoding;
                        #[path = "GolombRiceIntegerCodec.rs"]
                        mod golomb_rice_integer_codec;
                        #[path = "GolombRiceIntegerEncoding.rs"]
                        mod golomb_rice_integer_encoding;

                        pub use experimental_codec::ExperimentalCodec;
                        pub use experimental_encoding::ExperimentalEncoding;
                        pub use golomb_integer_codec::GolombIntegerCodec;
                        pub use golomb_integer_encoding::GolombIntegerEncoding;
                        pub use golomb_long_codec::GolombLongCodec;
                        pub use golomb_long_encoding::GolombLongEncoding;
                        pub use golomb_rice_integer_codec::GolombRiceIntegerCodec;
                        pub use golomb_rice_integer_encoding::GolombRiceIntegerEncoding;
                    }

                    #[allow(non_snake_case)]
                    pub mod huffmanUtils {
                        #[path = "HuffmanBitCode.rs"]
                        mod huffman_bit_code;
                        #[path = "HuffmanCanoncialCodeGenerator.rs"]
                        mod huffman_canoncial_code_generator;
                        #[path = "HuffmanLeaf.rs"]
                        mod huffman_leaf;
                        #[path = "HuffmanNode.rs"]
                        mod huffman_node;
                        #[path = "HuffmanParams.rs"]
                        mod huffman_params;
                        #[path = "HuffmanParamsCalculator.rs"]
                        mod huffman_params_calculator;
                        #[path = "HuffmanTree.rs"]
                        mod huffman_tree;

                        pub use huffman_bit_code::HuffmanBitCode;
                        pub use huffman_canoncial_code_generator::HuffmanCanoncialCodeGenerator;
                        pub use huffman_leaf::HuffmanLeaf;
                        pub use huffman_node::HuffmanNode;
                        pub use huffman_params::HuffmanParams;
                        pub use huffman_params_calculator::HuffmanParamsCalculator;
                        pub use huffman_tree::HuffmanTree;
                    }
                }

                pub mod external {
                    #[path = "ByteArrayStopCodec.rs"]
                    mod byte_array_stop_codec;
                    #[path = "ByteArrayStopEncoding.rs"]
                    mod byte_array_stop_encoding;
                    #[path = "ExternalByteArrayCodec.rs"]
                    mod external_byte_array_codec;
                    #[path = "ExternalByteArrayEncoding.rs"]
                    mod external_byte_array_encoding;
                    #[path = "ExternalByteCodec.rs"]
                    mod external_byte_codec;
                    #[path = "ExternalByteEncoding.rs"]
                    mod external_byte_encoding;
                    #[path = "ExternalCodec.rs"]
                    mod external_codec;
                    #[path = "ExternalEncoding.rs"]
                    mod external_encoding;
                    #[path = "ExternalIntegerCodec.rs"]
                    mod external_integer_codec;
                    #[path = "ExternalIntegerEncoding.rs"]
                    mod external_integer_encoding;
                    #[path = "ExternalLongCodec.rs"]
                    mod external_long_codec;
                    #[path = "ExternalLongEncoding.rs"]
                    mod external_long_encoding;

                    pub use byte_array_stop_codec::ByteArrayStopCodec;
                    pub use byte_array_stop_encoding::ByteArrayStopEncoding;
                    pub use external_byte_array_codec::ExternalByteArrayCodec;
                    pub use external_byte_array_encoding::ExternalByteArrayEncoding;
                    pub use external_byte_codec::ExternalByteCodec;
                    pub use external_byte_encoding::ExternalByteEncoding;
                    pub use external_codec::ExternalCodec;
                    pub use external_encoding::ExternalEncoding;
                    pub use external_integer_codec::ExternalIntegerCodec;
                    pub use external_integer_encoding::ExternalIntegerEncoding;
                    pub use external_long_codec::ExternalLongCodec;
                    pub use external_long_encoding::ExternalLongEncoding;
                }

                pub mod reader {
                    #[path = "CramRecordReader.rs"]
                    mod cram_record_reader;
                    #[path = "DataSeriesReader.rs"]
                    mod data_series_reader;

                    pub use cram_record_reader::CramRecordReader;
                    pub use data_series_reader::DataSeriesReader;
                }

                pub mod readfeatures {
                    #[path = "BaseQualityScore.rs"]
                    mod base_quality_score;
                    #[path = "Bases.rs"]
                    mod bases;
                    #[path = "Deletion.rs"]
                    mod deletion;
                    #[path = "HardClip.rs"]
                    mod hard_clip;
                    #[path = "InsertBase.rs"]
                    mod insert_base;
                    #[path = "Insertion.rs"]
                    mod insertion;
                    #[path = "Padding.rs"]
                    mod padding;
                    #[path = "ReadBase.rs"]
                    mod read_base;
                    #[path = "ReadFeature.rs"]
                    mod read_feature;
                    #[path = "RefSkip.rs"]
                    mod ref_skip;
                    #[path = "Scores.rs"]
                    mod scores;
                    #[path = "SoftClip.rs"]
                    mod soft_clip;
                    #[path = "Substitution.rs"]
                    mod substitution;

                    pub use base_quality_score::BaseQualityScore;
                    pub use bases::Bases;
                    pub use deletion::Deletion;
                    pub use hard_clip::HardClip;
                    pub use insert_base::InsertBase;
                    pub use insertion::Insertion;
                    pub use padding::Padding;
                    pub use read_base::ReadBase;
                    pub use read_feature::ReadFeature;
                    pub use ref_skip::RefSkip;
                    pub use scores::Scores;
                    pub use soft_clip::SoftClip;
                    pub use substitution::Substitution;
                }

                pub mod writer {
                    #[path = "CramRecordWriter.rs"]
                    mod cram_record_writer;
                    #[path = "DataSeriesWriter.rs"]
                    mod data_series_writer;

                    pub use cram_record_writer::CramRecordWriter;
                    pub use data_series_writer::DataSeriesWriter;
                }
            }

            pub mod io {
                #[path = "BitInputStream.rs"]
                mod bit_input_stream;
                #[path = "BitOutputStream.rs"]
                mod bit_output_stream;
                #[path = "CountingInputStream.rs"]
                mod counting_input_stream;
                #[path = "CRAMByteReader.rs"]
                mod cram_byte_reader;
                #[path = "CRAMByteWriter.rs"]
                mod cram_byte_writer;
                #[path = "CramInt.rs"]
                mod cram_int;
                #[path = "CramIntArray.rs"]
                mod cram_int_array;
                #[path = "CRC32InputStream.rs"]
                mod crc32_input_stream;
                #[path = "CRC32OutputStream.rs"]
                mod crc32_output_stream;
                #[path = "DefaultBitInputStream.rs"]
                mod default_bit_input_stream;
                #[path = "DefaultBitOutputStream.rs"]
                mod default_bit_output_stream;
                #[path = "InputStreamUtils.rs"]
                mod input_stream_utils;
                #[path = "ITF8.rs"]
                mod itf8;
                #[path = "LTF8.rs"]
                mod ltf8;

                pub use bit_input_stream::BitInputStream;
                pub use bit_output_stream::BitOutputStream;
                pub use counting_input_stream::CountingInputStream;
                pub use cram_byte_reader::CRAMByteReader;
                pub use cram_byte_writer::CRAMByteWriter;
                pub use cram_int::CramInt;
                pub use cram_int_array::CramIntArray;
                pub use crc32_input_stream::CRC32InputStream;
                pub use crc32_output_stream::CRC32OutputStream;
                pub use default_bit_input_stream::DefaultBitInputStream;
                pub use default_bit_output_stream::DefaultBitOutputStream;
                pub use input_stream_utils::{CramInput, InputStreamUtils};
                pub use itf8::ITF8;
                pub use ltf8::LTF8;
            }

            pub mod r#ref {
                #[path = "CRAMLazyReferenceSource.rs"]
                mod cram_lazy_reference_source;
                #[path = "CRAMReferenceSource.rs"]
                mod cram_reference_source;
                #[path = "EnaRefService.rs"]
                mod ena_ref_service;
                #[path = "GaveUpException.rs"]
                mod gave_up_exception;
                #[path = "ReferenceBases.rs"]
                mod reference_bases;
                #[path = "ReferenceContext.rs"]
                mod reference_context;
                #[path = "ReferenceContextType.rs"]
                mod reference_context_type;
                #[path = "ReferenceSource.rs"]
                mod reference_source;
                #[path = "SharedContigs.rs"]
                pub(crate) mod shared_contigs;

                pub use cram_lazy_reference_source::CRAMLazyReferenceSource;
                pub use cram_reference_source::CRAMReferenceSource;
                pub use ena_ref_service::{EnaRefService, EnaResponse};
                pub use gave_up_exception::GaveUpException;
                #[doc(hidden)]
                pub use reference_bases::ReferenceBases;
                pub use reference_context::ReferenceContext;
                pub use reference_context_type::ReferenceContextType;
                pub use reference_source::ReferenceSource;
            }

            pub mod structure {
                #[path = "AlignmentContext.rs"]
                mod alignment_context;
                #[path = "AlignmentSpan.rs"]
                mod alignment_span;
                #[path = "CompressionHeader.rs"]
                mod compression_header;
                #[path = "CompressionHeaderEncodingMap.rs"]
                mod compression_header_encoding_map;
                #[path = "CompressorCache.rs"]
                mod compressor_cache;
                #[path = "CompressorDescriptor.rs"]
                mod compressor_descriptor;
                #[path = "Container.rs"]
                mod container;
                #[path = "ContainerHeader.rs"]
                mod container_header;
                #[path = "CRAMCodecModelContext.rs"]
                mod cram_codec_model_context;
                #[path = "CRAMCompressionProfile.rs"]
                mod cram_compression_profile;
                #[path = "CRAMCompressionRecord.rs"]
                mod cram_compression_record;
                #[path = "CRAMEncodingStrategy.rs"]
                mod cram_encoding_strategy;
                #[path = "CramHeader.rs"]
                mod cram_header;
                #[path = "CRAMRecordReadFeatures.rs"]
                mod cram_record_read_features;
                #[path = "DataSeries.rs"]
                mod data_series;
                #[path = "DataSeriesType.rs"]
                mod data_series_type;
                #[path = "EncodingDescriptor.rs"]
                mod encoding_descriptor;
                #[path = "EncodingID.rs"]
                mod encoding_id;
                #[path = "ReadTag.rs"]
                mod read_tag;
                #[path = "Slice.rs"]
                mod slice;
                #[path = "SliceBlocks.rs"]
                mod slice_blocks;
                #[path = "SliceBlocksReadStreams.rs"]
                mod slice_blocks_read_streams;
                #[path = "SliceBlocksWriteStreams.rs"]
                mod slice_blocks_write_streams;
                #[path = "SubstitutionBase.rs"]
                mod substitution_base;
                #[path = "SubstitutionMatrix.rs"]
                mod substitution_matrix;
                #[path = "TagKeyCache.rs"]
                mod tag_key_cache;

                pub use alignment_context::AlignmentContext;
                pub use alignment_span::AlignmentSpan;
                pub use compression_header::CompressionHeader;
                pub(crate) use compression_header::WriterHeader;
                pub use compression_header_encoding_map::CompressionHeaderEncodingMap;
                pub use compressor_cache::CompressorCache;
                pub use compressor_descriptor::CompressorDescriptor;
                pub use container::Container;
                pub use container_header::ContainerHeader;
                pub use cram_codec_model_context::{CRAMCodecModelContext, CodecRecord};
                pub use cram_compression_profile::CRAMCompressionProfile;
                pub use cram_compression_record::{CRAMCompressionRecord, CRAMConversionError};
                pub use cram_encoding_strategy::{
                    CRAMEncodingStrategy, CompressorMap, TrialCandidatesMap,
                };
                pub use cram_header::CramHeader;
                pub use cram_record_read_features::{
                    CRAMReadFeature, CRAMRecordReadFeatures, DecodeResult,
                };
                pub use data_series::DataSeries;
                pub use data_series_type::DataSeriesType;
                pub use encoding_descriptor::EncodingDescriptor;
                pub use encoding_id::EncodingID;
                pub use read_tag::{ReadTag, ReadTagError};
                pub(crate) use slice::SliceOutline;
                pub use slice::{MultiRefAlignmentSpans, Slice};
                pub use slice_blocks::SliceBlocks;
                pub use slice_blocks_read_streams::SliceBlocksReadStreams;
                pub(crate) use slice_blocks_write_streams::RawStreams;
                pub use slice_blocks_write_streams::SliceBlocksWriteStreams;
                pub use substitution_base::SubstitutionBase;
                pub use substitution_matrix::SubstitutionMatrix;
                pub use tag_key_cache::{TagKeyCache, TagKeyInfo};

                pub mod block {
                    #[path = "BlockCompressionMethod.rs"]
                    mod block_compression_method;
                    #[path = "BlockContentType.rs"]
                    mod block_content_type;
                    #[path = "Block.rs"]
                    mod block_impl;

                    pub use block_compression_method::BlockCompressionMethod;
                    pub use block_content_type::BlockContentType;
                    pub use block_impl::Block;
                }
            }
        }

        pub mod example {
            #[path = "ExampleSamUsage.rs"]
            mod example_sam_usage;
            #[path = "PrintReadsExample.rs"]
            mod print_reads_example;

            pub use example_sam_usage::ExampleSamUsage;
            pub use print_reads_example::PrintReadsExample;
        }

        pub mod fastq {
            #[path = "AsyncFastqWriter.rs"]
            mod async_fastq_writer;
            #[path = "BasicFastqWriter.rs"]
            mod basic_fastq_writer;
            #[path = "FastqConstants.rs"]
            mod fastq_constants;
            #[path = "FastqEncoder.rs"]
            mod fastq_encoder;
            #[path = "FastqReader.rs"]
            mod fastq_reader;
            #[path = "FastqRecord.rs"]
            mod fastq_record;
            #[path = "FastqWriter.rs"]
            mod fastq_writer;
            #[path = "FastqWriterFactory.rs"]
            mod fastq_writer_factory;

            pub use async_fastq_writer::AsyncFastqWriter;
            pub use basic_fastq_writer::BasicFastqWriter;
            pub use fastq_constants::{FastqConstants, FastqExtensions};
            pub use fastq_encoder::FastqEncoder;
            pub use fastq_reader::FastqReader;
            pub use fastq_record::FastqRecord;
            pub use fastq_writer::FastqWriter;
            pub use fastq_writer_factory::FastqWriterFactory;
        }

        pub mod filter {
            #[path = "AbstractJavascriptFilter.rs"]
            mod abstract_javascript_filter;
            #[path = "AggregateFilter.rs"]
            mod aggregate_filter;
            #[path = "AlignedFilter.rs"]
            mod aligned_filter;
            #[path = "DuplicateReadFilter.rs"]
            mod duplicate_read_filter;
            #[path = "FailsVendorReadQualityFilter.rs"]
            mod fails_vendor_read_quality_filter;
            #[path = "FilteringIterator.rs"]
            mod filtering_iterator;
            #[path = "FilteringSamIterator.rs"]
            mod filtering_sam_iterator;
            #[path = "InsertSizeFilter.rs"]
            mod insert_size_filter;
            #[path = "IntervalFilter.rs"]
            mod interval_filter;
            #[path = "IntervalKeepPairFilter.rs"]
            mod interval_keep_pair_filter;
            #[path = "InvertFilter.rs"]
            mod invert_filter;
            #[path = "JavascriptSamRecordFilter.rs"]
            mod javascript_sam_record_filter;
            #[path = "MappingQualityFilter.rs"]
            mod mapping_quality_filter;
            #[path = "NotPrimaryAlignmentFilter.rs"]
            mod not_primary_alignment_filter;
            #[path = "OverclippedReadFilter.rs"]
            mod overclipped_read_filter;
            #[path = "ReadNameFilter.rs"]
            mod read_name_filter;
            #[path = "SamRecordFilter.rs"]
            mod sam_record_filter;
            pub(crate) mod script;
            #[path = "SecondaryAlignmentFilter.rs"]
            mod secondary_alignment_filter;
            #[path = "SecondaryOrSupplementaryFilter.rs"]
            mod secondary_or_supplementary_filter;
            #[path = "SolexaNoiseFilter.rs"]
            mod solexa_noise_filter;
            #[path = "TagFilter.rs"]
            mod tag_filter;
            #[path = "WholeReadClippedFilter.rs"]
            mod whole_read_clipped_filter;

            pub use abstract_javascript_filter::AbstractJavascriptFilter;
            pub(crate) use abstract_javascript_filter::ScriptException;
            pub use aggregate_filter::AggregateFilter;
            pub use aligned_filter::AlignedFilter;
            pub use duplicate_read_filter::DuplicateReadFilter;
            pub use fails_vendor_read_quality_filter::FailsVendorReadQualityFilter;
            #[allow(deprecated)]
            pub use filtering_iterator::FilteringIterator;
            pub use filtering_sam_iterator::{FilteringIteratorError, FilteringSamIterator};
            pub use insert_size_filter::InsertSizeFilter;
            pub use interval_filter::IntervalFilter;
            pub use interval_keep_pair_filter::IntervalKeepPairFilter;
            pub use invert_filter::InvertFilter;
            pub use javascript_sam_record_filter::JavascriptSamRecordFilter;
            pub use mapping_quality_filter::MappingQualityFilter;
            #[allow(deprecated)]
            pub use not_primary_alignment_filter::NotPrimaryAlignmentFilter;
            pub use overclipped_read_filter::OverclippedReadFilter;
            pub use read_name_filter::ReadNameFilter;
            pub use sam_record_filter::SamRecordFilter;
            pub use secondary_alignment_filter::SecondaryAlignmentFilter;
            pub use secondary_or_supplementary_filter::SecondaryOrSupplementaryFilter;
            pub use solexa_noise_filter::SolexaNoiseFilter;
            pub use tag_filter::TagFilter;
            pub use whole_read_clipped_filter::WholeReadClippedFilter;
        }

        pub mod liftover {
            #[path = "Chain.rs"]
            mod chain;
            #[path = "LiftOver.rs"]
            mod lift_over;

            pub use chain::{Chain, ChainError, ContinuousBlock};
            pub use lift_over::{LiftOver, PartialLiftover};
        }

        pub mod metrics {
            #[path = "Header.rs"]
            mod header;
            #[path = "MetricBase.rs"]
            mod metric_base;
            #[path = "MetricsFile.rs"]
            mod metrics_file;
            #[path = "StringHeader.rs"]
            mod string_header;
            #[path = "VersionHeader.rs"]
            mod version_header;

            pub use header::Header;
            pub use metric_base::{MetricBase, MetricField};
            pub use metrics_file::{
                MetricColumn, MetricHeader, MetricHistogramKey, MetricSchema, MetricsFile,
                ObjectKey,
            };
            pub use string_header::StringHeader;
            pub use version_header::VersionHeader;
        }

        pub mod reference {
            #[path = "AbstractFastaSequenceFile.rs"]
            mod abstract_fasta_sequence_file;
            #[path = "AbstractIndexedFastaSequenceFile.rs"]
            mod abstract_indexed_fasta_sequence_file;
            #[path = "BlockCompressedIndexedFastaSequenceFile.rs"]
            mod block_compressed_indexed_fasta_sequence_file;
            #[path = "ContigIdentity.rs"]
            mod contig_identity;
            #[path = "FastaReferenceWriter.rs"]
            mod fasta_reference_writer;
            #[path = "FastaReferenceWriterBuilder.rs"]
            mod fasta_reference_writer_builder;
            #[path = "FastaSequenceFile.rs"]
            mod fasta_sequence_file;
            #[path = "FastaSequenceIndex.rs"]
            mod fasta_sequence_index;
            #[path = "FastaSequenceIndexCreator.rs"]
            mod fasta_sequence_index_creator;
            #[path = "FastaSequenceIndexEntry.rs"]
            mod fasta_sequence_index_entry;
            #[path = "IndexedFastaSequenceFile.rs"]
            mod indexed_fasta_sequence_file;
            #[path = "ReferenceSequence.rs"]
            mod reference_sequence;
            #[path = "ReferenceSequenceFile.rs"]
            mod reference_sequence_file;
            #[path = "ReferenceSequenceFileFactory.rs"]
            mod reference_sequence_file_factory;
            #[path = "ReferenceSequenceFileWalker.rs"]
            mod reference_sequence_file_walker;
            #[path = "SamLocusAndReferenceIterator.rs"]
            mod sam_locus_and_reference_iterator;

            pub use abstract_fasta_sequence_file::AbstractFastaSequenceFile;
            pub use abstract_indexed_fasta_sequence_file::AbstractIndexedFastaSequenceFile;
            pub use block_compressed_indexed_fasta_sequence_file::BlockCompressedIndexedFastaSequenceFile;
            #[doc(hidden)]
            pub use contig_identity::ContigIdentity;
            pub(crate) use contig_identity::{ContigPlace, FileIdentity, SMALL_CONTIG};
            pub use fasta_reference_writer::{FastaReferenceWriter, FastaReferenceWriterError};
            pub use fasta_reference_writer_builder::FastaReferenceWriterBuilder;
            pub use fasta_sequence_file::FastaSequenceFile;
            pub use fasta_sequence_index::FastaSequenceIndex;
            pub use fasta_sequence_index_creator::FastaSequenceIndexCreator;
            pub use fasta_sequence_index_entry::FastaSequenceIndexEntry;
            pub use indexed_fasta_sequence_file::IndexedFastaSequenceFile;
            pub use reference_sequence::ReferenceSequence;
            pub use reference_sequence_file::ReferenceSequenceFile;
            pub use reference_sequence_file_factory::ReferenceSequenceFileFactory;
            pub use reference_sequence_file_walker::ReferenceSequenceFileWalker;
            pub use sam_locus_and_reference_iterator::{
                SAMLocusAndReference, SamLocusAndReferenceError, SamLocusAndReferenceIterator,
            };
        }

        pub mod seekablestream {
            #[path = "ByteArraySeekableStream.rs"]
            mod byte_array_seekable_stream;
            #[path = "ISeekableStreamFactory.rs"]
            mod i_seekable_stream_factory;
            #[path = "ReadableSeekableStreamByteChannel.rs"]
            mod readable_seekable_stream_byte_channel;
            #[path = "SeekableBufferedStream.rs"]
            mod seekable_buffered_stream;
            #[path = "SeekableFileStream.rs"]
            mod seekable_file_stream;
            #[path = "SeekableFTPStream.rs"]
            mod seekable_ftp_stream;
            #[path = "SeekableFTPStreamHelper.rs"]
            mod seekable_ftp_stream_helper;
            #[path = "SeekableHTTPStream.rs"]
            mod seekable_http_stream;
            #[path = "SeekableMemoryStream.rs"]
            mod seekable_memory_stream;
            #[path = "SeekablePathStream.rs"]
            mod seekable_path_stream;
            #[path = "SeekableStream.rs"]
            mod seekable_stream;
            #[path = "SeekableStreamFactory.rs"]
            mod seekable_stream_factory;
            #[path = "UserPasswordInput.rs"]
            mod user_password_input;

            pub use byte_array_seekable_stream::ByteArraySeekableStream;
            pub use i_seekable_stream_factory::{ISeekableStreamFactory, SeekableWrapper};
            pub use readable_seekable_stream_byte_channel::ReadableSeekableStreamByteChannel;
            pub use seekable_buffered_stream::SeekableBufferedStream;
            pub use seekable_file_stream::SeekableFileStream;
            pub use seekable_ftp_stream::SeekableFTPStream;
            pub use seekable_ftp_stream_helper::SeekableFTPStreamHelper;
            pub use seekable_http_stream::SeekableHTTPStream;
            pub use seekable_memory_stream::SeekableMemoryStream;
            pub use seekable_path_stream::SeekablePathStream;
            pub use seekable_stream::SeekableStream;
            pub use seekable_stream_factory::{SeekableFactoryError, SeekableStreamFactory};
            pub use user_password_input::UserPasswordInput;
        }

        pub mod util {
            #[path = "AbstractAsyncWriter.rs"]
            mod abstract_async_writer;
            #[path = "AbstractIterator.rs"]
            mod abstract_iterator;
            #[path = "AbstractLocusInfo.rs"]
            mod abstract_locus_info;
            #[path = "AbstractLocusIterator.rs"]
            mod abstract_locus_iterator;
            #[path = "AbstractProgressLogger.rs"]
            mod abstract_progress_logger;
            #[path = "AbstractRecordAndOffset.rs"]
            mod abstract_record_and_offset;
            #[path = "AsciiWriter.rs"]
            mod ascii_writer;
            #[path = "AsyncBlockCompressedInputStream.rs"]
            mod async_block_compressed_input_stream;
            #[path = "AsyncBufferedIterator.rs"]
            mod async_buffered_iterator;
            #[path = "BinaryCodec.rs"]
            mod binary_codec;
            #[path = "BlockCompressedFilePointerUtil.rs"]
            mod block_compressed_file_pointer_util;
            #[path = "BlockCompressedInputStream.rs"]
            mod block_compressed_input_stream;
            #[path = "BlockCompressedOutputStream.rs"]
            mod block_compressed_output_stream;
            #[path = "BlockCompressedStreamConstants.rs"]
            mod block_compressed_stream_constants;
            #[path = "BlockGunzipper.rs"]
            mod block_gunzipper;
            #[path = "BufferedLineReader.rs"]
            pub(crate) mod buffered_line_reader;
            #[path = "CharacterReads.rs"]
            mod character_reads;
            #[path = "CigarUtil.rs"]
            mod cigar_util;
            #[path = "CloseableIterator.rs"]
            mod closeable_iterator;
            #[path = "CloserUtil.rs"]
            mod closer_util;
            #[path = "CodeUtil.rs"]
            mod code_util;
            #[path = "CollectionUtil.rs"]
            mod collection_util;
            #[path = "ComparableTuple.rs"]
            mod comparable_tuple;
            #[path = "CoordMath.rs"]
            mod coord_math;
            #[path = "CoordSpanInputSteam.rs"]
            mod coord_span_input_steam;
            #[path = "CountingLocusIterator.rs"]
            mod counting_locus_iterator;
            #[path = "CustomGzipOutputStream.rs"]
            mod custom_gzip_output_stream;
            #[path = "GzipPieces.rs"]
            mod gzip_pieces;
            pub use gzip_pieces::{GzipPieces, GzipQueue};
            #[path = "DateParser.rs"]
            mod date_parser;
            #[path = "DelegatingIterator.rs"]
            mod delegating_iterator;
            #[path = "DiskBackedQueue.rs"]
            mod disk_backed_queue;
            #[path = "EdgeReadIterator.rs"]
            mod edge_read_iterator;
            #[path = "EdgingRecordAndOffset.rs"]
            mod edging_record_and_offset;
            #[path = "FastHash.rs"]
            pub mod fast_hash;
            #[path = "FastLineReader.rs"]
            mod fast_line_reader;
            #[path = "FastqQualityFormat.rs"]
            mod fastq_quality_format;
            #[path = "FileAppendStreamLRUCache.rs"]
            mod file_append_stream_lru_cache;
            #[path = "FileExtensions.rs"]
            mod file_extensions;
            #[path = "FormatUtil.rs"]
            mod format_util;
            #[path = "GZIIndex.rs"]
            mod gzi_index;
            #[path = "GzipCodec.rs"]
            mod gzip_codec;
            #[path = "GzipReader.rs"]
            mod gzip_reader;
            #[path = "HeapLimit.rs"]
            pub mod heap_limit;
            #[path = "HeldMessages.rs"]
            pub mod held_messages;
            #[path = "Histogram.rs"]
            mod histogram;
            #[path = "HttpUtils.rs"]
            mod http_utils;
            #[path = "InputWarnings.rs"]
            pub(crate) mod input_warnings;
            #[path = "Interval.rs"]
            mod interval;
            #[path = "IntervalCodec.rs"]
            mod interval_codec;
            #[path = "IntervalCoordinateComparator.rs"]
            mod interval_coordinate_comparator;
            #[path = "IntervalList.rs"]
            mod interval_list;
            #[path = "IntervalListReferenceSequenceMask.rs"]
            mod interval_list_reference_sequence_mask;
            #[path = "IntervalListWriter.rs"]
            mod interval_list_writer;
            #[path = "IntervalTree.rs"]
            mod interval_tree;
            #[path = "IntervalTreeMap.rs"]
            mod interval_tree_map;
            #[path = "IntervalUtil.rs"]
            mod interval_util;
            #[path = "IOUtil.rs"]
            mod io_util;
            #[path = "Iso8601Date.rs"]
            mod iso8601_date;
            #[path = "IterableAdapter.rs"]
            mod iterable_adapter;
            #[path = "IterableOnceIterator.rs"]
            mod iterable_once_iterator;
            #[path = "Iterables.rs"]
            mod iterables;
            #[path = "Java17Decimal.rs"]
            pub(crate) mod java17_decimal;
            #[path = "Lazy.rs"]
            mod lazy;
            #[path = "LineReader.rs"]
            mod line_reader;
            #[path = "ListMap.rs"]
            mod list_map;
            #[path = "Locatable.rs"]
            mod locatable;
            #[path = "LocationAware.rs"]
            mod location_aware;
            #[path = "Locus.rs"]
            mod locus;
            #[path = "LocusComparator.rs"]
            mod locus_comparator;
            #[path = "LocusImpl.rs"]
            mod locus_impl;
            #[path = "LocusSlots.rs"]
            mod locus_slots;
            #[path = "Log.rs"]
            mod log;
            #[path = "Md5CalculatingInputStream.rs"]
            mod md5_calculating_input_stream;
            #[path = "Md5CalculatingOutputStream.rs"]
            mod md5_calculating_output_stream;
            #[path = "MergingIterator.rs"]
            mod merging_iterator;
            #[path = "Murmur3.rs"]
            mod murmur3;
            #[path = "OverlapDetector.rs"]
            mod overlap_detector;
            #[path = "Parallelism.rs"]
            pub mod parallelism;
            #[path = "PeekIterator.rs"]
            mod peek_iterator;
            #[path = "PeekableIterator.rs"]
            mod peekable_iterator;
            #[path = "PositionalOutputStream.rs"]
            mod positional_output_stream;
            #[path = "ProcessExecutor.rs"]
            mod process_executor;
            #[path = "ProgressLogger.rs"]
            mod progress_logger;
            #[path = "ProgressLoggerInterface.rs"]
            mod progress_logger_interface;
            #[path = "QualityEncodingDetector.rs"]
            mod quality_encoding_detector;
            #[path = "QualityUtil.rs"]
            mod quality_util;
            #[path = "ReferenceSequenceMask.rs"]
            mod reference_sequence_mask;
            #[path = "RelativeIso8601Date.rs"]
            mod relative_iso8601_date;
            #[path = "ResourceLimitedMap.rs"]
            mod resource_limited_map;
            #[path = "ResourceLimitedMapFunctor.rs"]
            mod resource_limited_map_functor;
            #[path = "RuntimeEOFException.rs"]
            mod runtime_eof_exception;
            #[path = "RuntimeIOException.rs"]
            mod runtime_io_exception;
            #[path = "RuntimeScriptException.rs"]
            mod runtime_script_exception;
            #[path = "SamConstants.rs"]
            mod sam_constants;
            #[path = "SamLocusIterator.rs"]
            mod sam_locus_iterator;
            #[path = "SamRecordIntervalIteratorFactory.rs"]
            mod sam_record_interval_iterator_factory;
            #[path = "SAMRecordPrefetchingIterator.rs"]
            mod sam_record_prefetching_iterator;
            #[path = "SamRecordTrackingBuffer.rs"]
            mod sam_record_tracking_buffer;
            #[path = "SamRecordWithOrdinal.rs"]
            mod sam_record_with_ordinal;
            #[path = "SequenceUtil.rs"]
            mod sequence_util;
            #[path = "SnappyLoader.rs"]
            mod snappy_loader;
            #[path = "SnappyLoaderInternal.rs"]
            mod snappy_loader_internal;
            #[path = "SolexaQualityConverter.rs"]
            mod solexa_quality_converter;
            #[path = "SortingCollection.rs"]
            mod sorting_collection;
            #[path = "SortingLongCollection.rs"]
            mod sorting_long_collection;
            #[path = "StopWatch.rs"]
            mod stop_watch;
            #[path = "StringLineReader.rs"]
            mod string_line_reader;
            #[path = "StringUtil.rs"]
            mod string_util;
            #[path = "TempStreamFactory.rs"]
            mod temp_stream_factory;
            #[path = "TerminatorlessBlockCompressedOutputStream.rs"]
            mod terminatorless_block_compressed_output_stream;
            #[path = "TestUtil.rs"]
            mod test_util;
            #[path = "TrimmingUtil.rs"]
            mod trimming_util;
            #[path = "Tuple.rs"]
            mod tuple;
            #[path = "WholeGenomeReferenceSequenceMask.rs"]
            mod whole_genome_reference_sequence_mask;

            pub use abstract_async_writer::{AbstractAsyncWriter, AsyncWriterSink};
            pub use abstract_iterator::AbstractIterator;
            pub use abstract_locus_info::AbstractLocusInfo;
            pub use abstract_locus_iterator::{AbstractLocusIterator, LocusIteratorError};
            pub use abstract_progress_logger::AbstractProgressLogger;
            pub use abstract_record_and_offset::{AbstractRecordAndOffset, AlignmentType};
            pub use ascii_writer::AsciiWriter;
            pub use async_block_compressed_input_stream::AsyncBlockCompressedInputStream;
            pub use async_buffered_iterator::AsyncBufferedIterator;
            pub(crate) use binary_codec::closed;
            pub use binary_codec::BinaryCodec;
            pub use block_compressed_file_pointer_util::BlockCompressedFilePointerUtil;
            pub(in crate::htsjdk::samtools) use block_compressed_input_stream::TextReads;
            pub use block_compressed_input_stream::{
                BlockCompressedInputStream, DecompressedBlock, FileTermination,
            };
            pub(crate) use block_compressed_output_stream::is_pipe;
            pub use block_compressed_output_stream::{BgzfOutput, BlockCompressedOutputStream};
            pub use block_compressed_stream_constants::BlockCompressedStreamConstants;
            pub use block_gunzipper::BlockGunzipper;
            pub(crate) use block_gunzipper::DataFormatException;
            #[allow(unused_imports)]
            pub(crate) use buffered_line_reader::decode_utf8;
            pub use buffered_line_reader::BufferedLineReader;
            pub(crate) use character_reads::CharacterReads;
            pub use cigar_util::CigarUtil;
            pub use closeable_iterator::{CloseableIterator, IteratorError, IteratorStream};
            pub use closer_util::{Closeable, CloserUtil};
            pub use code_util::CodeUtil;
            pub(crate) use collection_util::hash_step;
            pub use collection_util::{
                CollectionSet, CollectionUtil, DefaultingMap, DefaultingMapFactory, MultiMap,
                ObjectToStringComparator, Partitioner,
            };
            pub use comparable_tuple::{ComparableTuple, JavaComparable};
            pub use coord_math::CoordMath;
            pub use coord_span_input_steam::CoordSpanInputSteam;
            pub use counting_locus_iterator::{CountedLocus, CountingLocusIterator, LocusCounter};
            pub use custom_gzip_output_stream::CustomGzipOutputStream;
            pub use date_parser::{DateParser, InvalidDateException};
            pub use delegating_iterator::DelegatingIterator;
            pub use disk_backed_queue::DiskBackedQueue;
            pub use edge_read_iterator::EdgeReadIterator;
            pub use edging_record_and_offset::{EdgingRecordAndOffset, EdgingRecordType};
            pub use fast_line_reader::FastLineReader;
            pub use fastq_quality_format::FastqQualityFormat;
            pub use file_append_stream_lru_cache::FileAppendStreamLRUCache;
            pub use file_extensions::FileExtensions;
            pub use format_util::{FormatType, FormatUtil, FormatValue};
            #[allow(unused_imports)]
            pub(crate) use gzi_index::file_uri;
            pub use gzi_index::{GZIIndex, GZIIndexer, IndexEntry as GZIIndexEntry};
            pub use gzip_codec::{GzipCodec, GzipFormat};
            pub(crate) use gzip_reader::{gzip_header_length, is_gzip, GzipReader, Whole};
            pub use histogram::{Histogram, HistogramBin, HistogramKey};
            pub use http_utils::{
                HttpError, HttpMethod, HttpProxy, HttpRequest, HttpResponse, HttpTransport,
                HttpUtils, NativeHttpTransport,
            };
            pub use interval::Interval;
            pub use interval_codec::IntervalCodec;
            pub use interval_coordinate_comparator::IntervalCoordinateComparator;
            pub use interval_list::{IntervalList, IntervalMergerIterator};
            pub use interval_list_reference_sequence_mask::IntervalListReferenceSequenceMask;
            pub use interval_list_writer::IntervalListWriter;
            pub use interval_tree::{
                IntervalTree, IntervalTreeIterator, IntervalTreeNode, IntervalTreeValuesIterator,
            };
            pub use interval_tree_map::{
                IntervalTreeMap, IntervalTreeMapEntry, IntervalTreeMapIterator,
            };
            pub use interval_util::{IntervalCombiner, IntervalUtil};
            pub(crate) use io_util::BufferedFile;
            pub use io_util::{IOUtil, IOUtilError, IOUtilLines, IOUtilOutput};
            pub use iso8601_date::Iso8601Date;
            pub use iterable_adapter::IterableAdapter;
            pub use iterable_once_iterator::IterableOnceIterator;
            pub use iterables::Iterables;
            pub use lazy::{Lazy, LazyInitializer};
            pub use line_reader::LineReader;
            pub use list_map::ListMap;
            pub use locatable::Locatable;
            pub use location_aware::LocationAware;
            pub use locus::Locus;
            pub use locus_comparator::LocusComparator;
            pub use locus_impl::LocusImpl;
            pub use log::{Log, LogLevel, LogPart, LogStream};
            pub use md5_calculating_input_stream::Md5CalculatingInputStream;
            pub use md5_calculating_output_stream::Md5CalculatingOutputStream;
            pub use merging_iterator::{MergingIterator, MergingIteratorError};
            pub use murmur3::Murmur3;
            pub use overlap_detector::OverlapDetector;
            pub use peek_iterator::PeekIterator;
            pub use peekable_iterator::PeekableIterator;
            pub use positional_output_stream::PositionalOutputStream;
            pub use process_executor::{ExitStatusAndOutput, ProcessExecutor, ProcessFailure};
            pub use progress_logger::ProgressLogger;
            pub use progress_logger_interface::ProgressLoggerInterface;
            pub use quality_encoding_detector::{
                FileContext, QualityEncodingDetector, SamQualityRecord,
            };
            pub use quality_util::{QualityRecord, QualityUtil};
            pub use reference_sequence_mask::ReferenceSequenceMask;
            pub use relative_iso8601_date::RelativeIso8601Date;
            pub use resource_limited_map::ResourceLimitedMap;
            pub use resource_limited_map_functor::ResourceLimitedMapFunctor;
            pub use runtime_eof_exception::RuntimeEOFException;
            pub(crate) use runtime_io_exception::CheckedMessage;
            pub use runtime_io_exception::RuntimeIOException;
            pub use runtime_script_exception::RuntimeScriptException;
            pub use sam_constants::SamConstants;
            pub use sam_locus_iterator::{LocusInfo, RecordAndOffset, SamLocusIterator};
            pub use sam_record_interval_iterator_factory::{
                SamRecordIntervalIterator, SamRecordIntervalIteratorFactory,
            };
            pub use sam_record_prefetching_iterator::{
                SAMRecordPrefetchError, SAMRecordPrefetchingIterator,
            };
            pub use sam_record_tracking_buffer::SamRecordTrackingBuffer;
            pub use sam_record_with_ordinal::SamRecordWithOrdinal;
            pub use sequence_util::{
                SequenceListsDifferException, SequenceUtil, SequenceUtilError,
            };
            pub use snappy_loader::SnappyLoader;
            #[doc = crate::internal_api_notice!()]
            pub use snappy_loader_internal::{
                SnappyInputStream, SnappyLoaderInternal, SnappyOutputStream,
            };
            pub use solexa_quality_converter::SolexaQualityConverter;
            #[doc(hidden)]
            pub use sorting_collection::OrderedSpill;
            pub(crate) use sorting_collection::{java_order, stable_sort};
            pub use sorting_collection::{
                FallibleComparator, SortingCollection, SortingCollectionCodec,
                SortingCollectionIterator, SortingError,
            };
            pub use sorting_long_collection::SortingLongCollection;
            pub use stop_watch::StopWatch;
            pub use string_line_reader::StringLineReader;
            pub(crate) use string_util::java_trim;
            pub use string_util::StringUtil;
            pub(crate) use temp_stream_factory::TempFile;
            pub use temp_stream_factory::{TempInputStream, TempOutputStream, TempStreamFactory};
            pub use terminatorless_block_compressed_output_stream::TerminatorlessBlockCompressedOutputStream;
            pub use test_util::{TestSerialization, TestUtil, TestUtilError};
            pub use trimming_util::TrimmingUtil;
            pub use tuple::{Tuple, TupleElement};
            pub use whole_genome_reference_sequence_mask::WholeGenomeReferenceSequenceMask;

            pub mod ftp {
                #[path = "FTPClient.rs"]
                mod ftp_client;
                #[path = "FTPReply.rs"]
                mod ftp_reply;
                #[path = "FTPStream.rs"]
                mod ftp_stream;
                #[path = "FTPUtils.rs"]
                mod ftp_utils;

                pub use ftp_client::{FTPClient, FTPEndpoint};
                pub use ftp_reply::FTPReply;
                pub use ftp_stream::FTPStream;
                pub use ftp_utils::FTPUtils;
            }

            pub mod htsget {
                #[path = "HtsgetClass.rs"]
                mod htsget_class;
                #[path = "HtsgetErrorResponse.rs"]
                mod htsget_error_response;
                #[path = "HtsgetFormat.rs"]
                mod htsget_format;
                #[path = "HtsgetMalformedResponseException.rs"]
                mod htsget_malformed_response_exception;
                #[path = "HtsgetPOSTRequest.rs"]
                mod htsget_post_request;
                #[path = "HtsgetRequest.rs"]
                mod htsget_request;
                #[path = "HtsgetRequestField.rs"]
                mod htsget_request_field;
                #[path = "HtsgetResponse.rs"]
                mod htsget_response;

                pub use htsget_class::HtsgetClass;
                pub use htsget_error_response::HtsgetErrorResponse;
                pub use htsget_format::HtsgetFormat;
                pub use htsget_malformed_response_exception::HtsgetMalformedResponseException;
                pub use htsget_post_request::HtsgetPOSTRequest;
                pub use htsget_request::{
                    HtsgetHttpRequest, HtsgetHttpResponse, HtsgetRequest, HtsgetRequestError,
                    HtsgetTransport,
                };
                pub use htsget_request_field::HtsgetRequestField;
                pub(crate) use htsget_response::ordered_json_documents;
                pub use htsget_response::{
                    HtsgetBlock, HtsgetDataStream, HtsgetResponse, HtsgetResponseError,
                };
            }

            pub mod nio {
                #[path = "DeleteOnExitPathHook.rs"]
                mod delete_on_exit_path_hook;

                pub use delete_on_exit_path_hook::DeleteOnExitPathHook;
            }

            pub mod zip {
                #[path = "DeflaterFactory.rs"]
                mod deflater_factory;
                #[path = "InflaterFactory.rs"]
                mod inflater_factory;
                #[path = "IntelInflater.rs"]
                pub(crate) mod intel_inflater;
                #[path = "LibdeflateDeflater.rs"]
                mod libdeflate_deflater;
                #[path = "LibdeflateInflater.rs"]
                mod libdeflate_inflater;
                #[path = "ZlibInflate.rs"]
                mod zlib_inflate;

                pub use deflater_factory::DeflaterFactory;
                pub use inflater_factory::{InflaterFactory, RejectedBlock};
                pub use libdeflate_deflater::{LibdeflateDeflater, LibdeflateInput};
                pub use libdeflate_inflater::LibdeflateInflater;
                pub use zlib_inflate::ZlibInflate;
            }
        }
    }

    pub mod tribble {
        #[path = "AbstractFeatureCodec.rs"]
        mod abstract_feature_codec;
        #[path = "AbstractFeatureReader.rs"]
        mod abstract_feature_reader;
        #[path = "AsciiFeatureCodec.rs"]
        mod ascii_feature_codec;
        #[path = "BinaryFeatureCodec.rs"]
        mod binary_feature_codec;
        #[path = "CloseableTribbleIterator.rs"]
        mod closeable_tribble_iterator;
        #[path = "Feature.rs"]
        mod feature;
        #[path = "FeatureCodec.rs"]
        mod feature_codec;
        #[path = "FeatureCodecHeader.rs"]
        mod feature_codec_header;
        #[path = "FeatureReader.rs"]
        mod feature_reader;
        #[path = "LinesAhead.rs"]
        pub mod lines_ahead;
        #[path = "MutableFeature.rs"]
        mod mutable_feature;
        #[path = "NameAwareCodec.rs"]
        mod name_aware_codec;
        #[path = "NamedFeature.rs"]
        mod named_feature;
        #[path = "SimpleFeature.rs"]
        mod simple_feature;
        #[path = "TabixFeatureReader.rs"]
        mod tabix_feature_reader;
        #[path = "TribbleException.rs"]
        mod tribble_exception;
        #[path = "Tribble.rs"]
        mod tribble_impl;
        #[path = "TribbleIndexedFeatureReader.rs"]
        mod tribble_indexed_feature_reader;

        pub use abstract_feature_codec::AbstractFeatureCodec;
        pub use abstract_feature_reader::{AbstractFeatureReader, ComponentMethods, EmptyIterator};
        pub use ascii_feature_codec::AsciiFeatureCodec;
        pub use binary_feature_codec::BinaryFeatureCodec;
        pub use closeable_tribble_iterator::CloseableTribbleIterator;
        pub use feature::Feature;
        pub use feature_codec::{BufferedScan, CodecSource, FeatureCodec};
        pub use feature_codec_header::FeatureCodecHeader;
        pub use feature_reader::FeatureReader;
        pub use mutable_feature::MutableFeature;
        pub use name_aware_codec::NameAwareCodec;
        pub use named_feature::NamedFeature;
        pub use simple_feature::SimpleFeature;
        pub use tabix_feature_reader::{TabixFeatureIterator, TabixFeatureReader};
        pub use tribble_exception::{TribbleException, TribbleExceptionKind};
        pub use tribble_impl::Tribble;
        pub use tribble_indexed_feature_reader::{
            TribbleFeatureIterator, TribbleIndexedFeatureReader,
        };

        pub mod annotation {
            #[path = "Strand.rs"]
            mod strand;

            pub use strand::Strand;
        }

        pub mod bed {
            #[path = "BEDCodec.rs"]
            mod bed_codec;
            #[path = "BEDFeature.rs"]
            mod bed_feature;
            #[path = "FullBEDFeature.rs"]
            mod full_bed_feature;
            #[path = "SimpleBEDFeature.rs"]
            mod simple_bed_feature;

            pub use bed_codec::{BEDCodec, StartOffset};
            pub use bed_feature::BEDFeature;
            pub use full_bed_feature::{Exon, Exon2, FullBEDFeature};
            pub use simple_bed_feature::SimpleBEDFeature;
        }

        pub mod example {
            #[path = "CountRecords.rs"]
            mod count_records;
            #[path = "ExampleBinaryCodec.rs"]
            mod example_binary_codec;
            #[path = "IndexToTable.rs"]
            mod index_to_table;
            #[path = "IndicesAreEqual.rs"]
            mod indices_are_equal;
            #[path = "ProfileIndexReading.rs"]
            mod profile_index_reading;

            pub use count_records::CountRecords;
            pub use example_binary_codec::ExampleBinaryCodec;
            pub use index_to_table::IndexToTable;
            pub use indices_are_equal::IndicesAreEqual;
            pub use profile_index_reading::ProfileIndexReading;
        }

        pub mod exception {
            #[path = "CodecLineParsingException.rs"]
            mod codec_line_parsing_exception;
            #[path = "UnsortedFileException.rs"]
            mod unsorted_file_exception;

            pub use codec_line_parsing_exception::CodecLineParsingException;
            pub use unsorted_file_exception::UnsortedFileException;
        }

        pub mod gff {
            #[path = "Gff3BaseData.rs"]
            mod gff3_base_data;
            #[path = "Gff3Codec.rs"]
            mod gff3_codec;
            #[path = "Gff3Constants.rs"]
            mod gff3_constants;
            #[path = "Gff3Feature.rs"]
            mod gff3_feature;
            #[path = "Gff3FeatureImpl.rs"]
            mod gff3_feature_impl;
            #[path = "Gff3Writer.rs"]
            mod gff3_writer;
            #[path = "SequenceRegion.rs"]
            mod sequence_region;

            pub use gff3_base_data::Gff3BaseData;
            pub use gff3_codec::{DecodeDepth, Gff3Codec, Gff3Directive};
            pub use gff3_constants::Gff3Constants;
            pub use gff3_feature::Gff3Feature;
            pub use gff3_feature_impl::Gff3FeatureImpl;
            pub use gff3_writer::Gff3Writer;
            pub use sequence_region::SequenceRegion;
        }

        pub mod index {
            #[path = "AbstractIndex.rs"]
            mod abstract_index;
            #[path = "Block.rs"]
            mod block;
            #[path = "ChrIndex.rs"]
            mod chr_index;
            #[path = "DynamicIndexCreator.rs"]
            mod dynamic_index_creator;
            #[path = "IndexCreator.rs"]
            mod index_creator;
            #[path = "IndexFactory.rs"]
            mod index_factory;
            #[path = "Index.rs"]
            mod index_impl;
            #[path = "MutableIndex.rs"]
            mod mutable_index;
            #[path = "TribbleIndexCreator.rs"]
            mod tribble_index_creator;

            pub use abstract_index::{AbstractIndex, IndexType};
            pub use block::Block;
            pub use chr_index::ChrIndex;
            pub use dynamic_index_creator::DynamicIndexCreator;
            pub use index_creator::IndexCreator;
            pub use index_factory::{
                FactoryCodec, IndexBalanceApproach, IndexFactory, IndexType as FactoryIndexType,
                LoadedIndex,
            };
            pub use index_impl::Index;
            pub use mutable_index::MutableIndex;
            pub use tribble_index_creator::TribbleIndexCreator;

            pub mod interval {
                #[path = "Interval.rs"]
                mod interval_impl;
                #[path = "IntervalIndexCreator.rs"]
                mod interval_index_creator;
                #[path = "IntervalTree.rs"]
                mod interval_tree;
                #[path = "IntervalTreeIndex.rs"]
                mod interval_tree_index;

                pub use interval_impl::Interval;
                pub use interval_index_creator::IntervalIndexCreator;
                pub use interval_tree::IntervalTree;
                pub use interval_tree_index::{IntervalChrIndex, IntervalTreeIndex};
            }

            pub mod linear {
                #[path = "LinearIndex.rs"]
                mod linear_index;
                #[path = "LinearIndexCreator.rs"]
                mod linear_index_creator;

                pub use linear_index::{LinearChrIndex, LinearIndex};
                pub use linear_index_creator::LinearIndexCreator;
            }

            pub mod tabix {
                #[path = "AllRefsTabixIndexCreator.rs"]
                mod all_refs_tabix_index_creator;
                #[path = "StreamBasedTabixIndexCreator.rs"]
                mod stream_based_tabix_index_creator;
                #[path = "TabixFormat.rs"]
                mod tabix_format;
                #[path = "TabixIndex.rs"]
                mod tabix_index;
                #[path = "TabixIndexCreator.rs"]
                mod tabix_index_creator;
                #[path = "TabixIndexMerger.rs"]
                mod tabix_index_merger;

                pub use all_refs_tabix_index_creator::AllRefsTabixIndexCreator;
                pub use stream_based_tabix_index_creator::{
                    StreamBasedTabixIndex, StreamBasedTabixIndexCreator,
                };
                pub use tabix_format::TabixFormat;
                pub use tabix_index::TabixIndex;
                pub(crate) use tabix_index_creator::invalid;
                pub use tabix_index_creator::TabixIndexCreator;
                pub use tabix_index_merger::TabixIndexMerger;
            }
        }

        #[allow(non_snake_case)]
        pub mod IntervalList {
            #[path = "IntervalListCodec.rs"]
            mod interval_list_codec;

            pub use interval_list_codec::IntervalListCodec;
        }

        pub mod readers {
            #[path = "AsciiLineReader.rs"]
            mod ascii_line_reader;
            #[path = "AsciiLineReaderIterator.rs"]
            mod ascii_line_reader_iterator;
            #[path = "BlockCompressedAsciiLineReader.rs"]
            mod block_compressed_ascii_line_reader;
            #[path = "LineIterator.rs"]
            mod line_iterator;
            #[path = "LineIteratorImpl.rs"]
            mod line_iterator_impl;
            #[path = "LineReader.rs"]
            mod line_reader;
            #[path = "LongLineBufferedReader.rs"]
            mod long_line_buffered_reader;
            #[path = "Positional.rs"]
            mod positional;
            #[path = "PositionalBufferedStream.rs"]
            mod positional_buffered_stream;
            #[path = "SynchronousLineReader.rs"]
            mod synchronous_line_reader;
            #[path = "TabixIteratorLineReader.rs"]
            mod tabix_iterator_line_reader;
            #[path = "TabixReader.rs"]
            mod tabix_reader;

            pub use ascii_line_reader::AsciiLineReader;
            pub use ascii_line_reader_iterator::AsciiLineReaderIterator;
            pub use block_compressed_ascii_line_reader::BlockCompressedAsciiLineReader;
            pub use line_iterator::LineIterator;
            pub use line_iterator_impl::LineIteratorImpl;
            pub use line_reader::LineReader;
            pub use long_line_buffered_reader::LongLineBufferedReader;
            pub use positional::Positional;
            pub use positional_buffered_stream::PositionalBufferedStream;
            pub use synchronous_line_reader::SynchronousLineReader;
            pub use tabix_iterator_line_reader::TabixIteratorLineReader;
            pub(crate) use tabix_reader::TabixFields;
            pub use tabix_reader::{TabixIterator, TabixReader};
        }

        pub mod util {
            #[path = "FTPHelper.rs"]
            mod ftp_helper;
            #[path = "HTTPHelper.rs"]
            mod http_helper;
            #[path = "LittleEndianInputStream.rs"]
            mod little_endian_input_stream;
            #[path = "LittleEndianOutputStream.rs"]
            mod little_endian_output_stream;
            #[path = "MathUtils.rs"]
            mod math_utils;
            #[path = "ParsingUtils.rs"]
            mod parsing_utils;
            #[path = "RemoteURLHelper.rs"]
            mod remote_url_helper;
            #[path = "TabixUtils.rs"]
            mod tabix_utils;
            #[path = "URLHelper.rs"]
            mod url_helper;
            #[path = "URLHelperFactory.rs"]
            mod url_helper_factory;

            pub use ftp_helper::FTPHelper;
            pub use http_helper::HTTPHelper;
            pub use little_endian_input_stream::LittleEndianInputStream;
            pub use little_endian_output_stream::LittleEndianOutputStream;
            pub use math_utils::{MathUtils, RunningStat};
            pub(crate) use parsing_utils::local_path;
            pub use parsing_utils::{Color, ParsingUtils};
            pub use remote_url_helper::RemoteURLHelper;
            pub use tabix_utils::{TIndex, TIntv, TPair64, TabixUtils};
            pub use url_helper::{URLHelper, URLInputStream};
            pub use url_helper_factory::URLHelperFactory;

            pub mod popgen {
                #[path = "HardyWeinbergCalculation.rs"]
                mod hardy_weinberg_calculation;

                pub use hardy_weinberg_calculation::{
                    HardyWeinbergCalculation, HardyWeinbergError,
                };
            }
        }
    }

    pub mod utils {
        #[path = "ClassFinder.rs"]
        mod class_finder;
        #[path = "ValidationUtils.rs"]
        mod validation_utils;

        pub use class_finder::{ClassFinder, ClassInfo};
        pub use validation_utils::{ValidationError, ValidationTarget, ValidationUtils};
    }

    pub mod variant {
        #[cfg(test)]
        mod tests;

        pub mod bcf2 {
            #[path = "BCF2Codec.rs"]
            mod bcf2_codec;
            #[path = "BCF2Decoder.rs"]
            mod bcf2_decoder;
            #[path = "BCF2GenotypeFieldDecoders.rs"]
            mod bcf2_genotype_field_decoders;
            #[path = "BCF2LazyGenotypesDecoder.rs"]
            mod bcf2_lazy_genotypes_decoder;
            #[path = "BCF2Type.rs"]
            mod bcf2_type;
            #[path = "BCF2Utils.rs"]
            mod bcf2_utils;
            #[path = "BCFVersion.rs"]
            mod bcf_version;

            pub(crate) use bcf2_codec::transfer;
            pub use bcf2_codec::{BCF2Codec, BCF2LazyData};
            pub(crate) use bcf2_codec::{CheckedInfo, InfoValue};
            pub use bcf2_decoder::BCF2Decoder;
            pub use bcf2_genotype_field_decoders::{BCF2FieldDecoder, BCF2GenotypeFieldDecoders};
            pub use bcf2_lazy_genotypes_decoder::BCF2LazyGenotypesDecoder;
            pub use bcf2_type::BCF2Type;
            pub use bcf2_utils::{BCF2Error, BCF2Utils};
            pub use bcf_version::BCFVersion;
        }

        pub mod example {
            #[path = "PrintVariantsExample.rs"]
            mod print_variants_example;

            pub use print_variants_example::PrintVariantsExample;
        }

        pub mod utils {
            #[path = "BinomialCoefficientUtil.rs"]
            mod binomial_coefficient_util;
            #[path = "GeneralUtils.rs"]
            mod general_utils;
            #[path = "SAMSequenceDictionaryExtractor.rs"]
            mod sam_sequence_dictionary_extractor;
            #[path = "VCFHeaderReader.rs"]
            mod vcf_header_reader;

            pub use binomial_coefficient_util::{
                BinomialCoefficientError, BinomialCoefficientUtil,
            };
            pub use general_utils::{GeneralUtils, GeneralUtilsError};
            pub use sam_sequence_dictionary_extractor::{
                DictionaryType, SAMSequenceDictionaryExtractor,
            };
            pub use vcf_header_reader::VCFHeaderReader;
        }

        /// Variant data types and numeric expressions for downstream filters.
        pub mod variantcontext {
            #[path = "Allele.rs"]
            mod allele;
            #[path = "CommonInfo.rs"]
            mod common_info;
            #[path = "FastGenotype.rs"]
            mod fast_genotype;
            #[path = "Genotype.rs"]
            mod genotype;
            #[path = "GenotypeBuilder.rs"]
            mod genotype_builder;
            #[path = "GenotypeJEXLContext.rs"]
            mod genotype_jexl_context;
            #[path = "GenotypeLikelihoods.rs"]
            mod genotype_likelihoods;
            #[path = "GenotypeNumLikelihoodsCache.rs"]
            mod genotype_num_likelihoods_cache;
            #[path = "GenotypeType.rs"]
            mod genotype_type;
            #[path = "GenotypesContext.rs"]
            mod genotypes_context;
            #[path = "InfoOrder.rs"]
            mod info_order;
            #[path = "JEXLMap.rs"]
            mod jexl_map;
            #[path = "JexlMissingValueTreatment.rs"]
            mod jexl_missing_value_treatment;
            #[path = "LazyGenotypesContext.rs"]
            mod lazy_genotypes_context;
            #[path = "SimpleAllele.rs"]
            mod simple_allele;
            #[path = "StructuralVariantType.rs"]
            mod structural_variant_type;
            #[path = "VariantAttributes.rs"]
            mod variant_attributes;
            #[path = "VariantContext.rs"]
            mod variant_context;
            #[path = "VariantContextBuilder.rs"]
            mod variant_context_builder;
            #[path = "VariantContextComparator.rs"]
            mod variant_context_comparator;
            #[path = "VariantContextUtils.rs"]
            mod variant_context_utils;
            #[path = "VariantJEXLContext.rs"]
            mod variant_jexl_context;

            pub use allele::{Allele, AlleleError};
            pub use common_info::{CommonInfo, CommonInfoError};
            pub use fast_genotype::{ExtendedAttributesView, FastGenotype};
            pub use genotype::{Genotype, GenotypeError, VariantAttribute, VariantLikelihoods};
            pub use genotype_builder::GenotypeBuilder;
            pub use genotype_jexl_context::GenotypeJEXLContext;
            pub use genotype_likelihoods::{
                GenotypeLikelihoods, GenotypeLikelihoodsAllelePair, GenotypeLikelihoodsError,
            };
            pub use genotype_num_likelihoods_cache::GenotypeNumLikelihoodsCache;
            pub use genotype_type::GenotypeType;
            pub use genotypes_context::{GenotypesContext, GenotypesContextError, InOrderIterator};
            pub use jexl_map::JEXLMap;
            pub use jexl_missing_value_treatment::JexlMissingValueTreatment;
            pub(crate) use lazy_genotypes_context::SharedLookup;
            pub use lazy_genotypes_context::{LazyData, LazyGenotypesContext, LazyParser};
            pub use simple_allele::{AlleleBuffer, AlleleBufferMut, SimpleAllele};
            pub use structural_variant_type::StructuralVariantType;
            pub use variant_attributes::VariantAttributes;
            pub(crate) use variant_attributes::{InfoTypes, Stored};
            pub use variant_context::{
                VariantAttributeView, VariantBoxedArray, VariantContext, VariantContextError,
                VariantContextWithBoxedArrays, VariantType, VariantValidation,
            };
            pub use variant_context_builder::{
                SharedVariantContext, VariantBuilderAttributes, VariantBuilderFilters,
                VariantContextBuilder,
            };
            pub use variant_context_comparator::VariantContextComparator;
            pub use variant_context_utils::{ExpressionError, JexlVCMatchExp, VariantContextUtils};
            pub use variant_jexl_context::VariantJEXLContext;

            pub mod filter {
                #[path = "CompoundFilter.rs"]
                mod compound_filter;
                #[path = "FilteringIterator.rs"]
                mod filtering_iterator;
                #[path = "FilteringVariantContextIterator.rs"]
                mod filtering_variant_context_iterator;
                #[path = "GenotypeQualityFilter.rs"]
                mod genotype_quality_filter;
                #[path = "HeterozygosityFilter.rs"]
                mod heterozygosity_filter;
                #[path = "JavascriptVariantFilter.rs"]
                mod javascript_variant_filter;
                #[path = "PassingVariantFilter.rs"]
                mod passing_variant_filter;
                mod script;
                #[path = "SnpFilter.rs"]
                mod snp_filter;
                #[path = "VariantContextFilter.rs"]
                mod variant_context_filter;

                pub use compound_filter::CompoundFilter;
                #[allow(deprecated)]
                pub use filtering_iterator::FilteringIterator;
                pub use filtering_variant_context_iterator::FilteringVariantContextIterator;
                pub use genotype_quality_filter::GenotypeQualityFilter;
                pub use heterozygosity_filter::HeterozygosityFilter;
                pub use javascript_variant_filter::JavascriptVariantFilter;
                pub use passing_variant_filter::PassingVariantFilter;
                pub use snp_filter::SnpFilter;
                pub use variant_context_filter::VariantContextFilter;
            }

            pub mod writer {
                #[path = "AsyncVariantContextWriter.rs"]
                mod async_variant_context_writer;
                #[path = "BCF2Encoder.rs"]
                mod bcf2_encoder;
                #[path = "BCF2FieldEncoder.rs"]
                mod bcf2_field_encoder;
                #[path = "BCF2FieldWriter.rs"]
                mod bcf2_field_writer;
                #[path = "BCF2FieldWriterManager.rs"]
                mod bcf2_field_writer_manager;
                #[path = "BCF2Writer.rs"]
                mod bcf2_writer;
                #[path = "IndexingVariantContextWriter.rs"]
                mod indexing_variant_context_writer;
                #[path = "IntGenotypeFieldAccessors.rs"]
                mod int_genotype_field_accessors;
                #[path = "Options.rs"]
                mod options;
                #[path = "SortingVariantContextWriter.rs"]
                mod sorting_variant_context_writer;
                #[path = "SortingVariantContextWriterBase.rs"]
                mod sorting_variant_context_writer_base;
                #[path = "VariantContextWriter.rs"]
                mod variant_context_writer;
                #[path = "VariantContextWriterBuilder.rs"]
                mod variant_context_writer_builder;
                #[path = "VCFWriter.rs"]
                mod vcf_writer;

                pub use async_variant_context_writer::AsyncVariantContextWriter;
                pub use bcf2_encoder::BCF2Encoder;
                pub use bcf2_field_encoder::{BCF2FieldEncoder, BCF2FieldEncoderKind};
                pub use bcf2_field_writer::{BCF2FieldWriter, BCF2FieldWriterKind};
                pub use bcf2_field_writer_manager::BCF2FieldWriterManager;
                pub use bcf2_writer::BCF2Writer;
                pub use indexing_variant_context_writer::IndexingVariantContextWriter;
                pub use int_genotype_field_accessors::{
                    ADAccessor, Accessor, DPAccessor, GQAccessor, IntGenotypeFieldAccessors,
                    PLAccessor,
                };
                pub use options::Options;
                pub use sorting_variant_context_writer::SortingVariantContextWriter;
                pub use sorting_variant_context_writer_base::SortingVariantContextWriterBase;
                pub use variant_context_writer::VariantContextWriter;
                pub use variant_context_writer_builder::{OutputType, VariantContextWriterBuilder};
                pub use vcf_writer::VCFWriter;
            }
        }

        pub mod vcf {
            #[path = "AbstractVCFCodec.rs"]
            mod abstract_vcf_codec;
            #[path = "VCF3Codec.rs"]
            mod vcf3_codec;
            #[path = "VCFAltHeaderLine.rs"]
            mod vcf_alt_header_line;
            #[path = "VCFCodec.rs"]
            mod vcf_codec;
            #[path = "VCFCompoundHeaderLine.rs"]
            mod vcf_compound_header_line;
            #[path = "VCFConstants.rs"]
            mod vcf_constants;
            #[path = "VCFContigHeaderLine.rs"]
            mod vcf_contig_header_line;
            #[path = "VCFEncoder.rs"]
            mod vcf_encoder;
            #[path = "VCFFileReader.rs"]
            mod vcf_file_reader;
            #[path = "VCFFilterHeaderLine.rs"]
            mod vcf_filter_header_line;
            #[path = "VCFFormatHeaderLine.rs"]
            mod vcf_format_header_line;
            #[path = "VCFHeader.rs"]
            mod vcf_header;
            #[path = "VCFHeaderLine.rs"]
            mod vcf_header_line;
            #[path = "VCFHeaderLineCount.rs"]
            mod vcf_header_line_count;
            #[path = "VCFHeaderLineTranslator.rs"]
            mod vcf_header_line_translator;
            #[path = "VCFHeaderLineType.rs"]
            mod vcf_header_line_type;
            #[path = "VCFHeaderVersion.rs"]
            mod vcf_header_version;
            #[path = "VCFInfoHeaderLine.rs"]
            mod vcf_info_header_line;
            #[path = "VCFIterator.rs"]
            mod vcf_iterator;
            #[path = "VCFIteratorBuilder.rs"]
            mod vcf_iterator_builder;
            #[path = "VCFMetaHeaderLine.rs"]
            mod vcf_meta_header_line;
            #[path = "VCFPassThruTextTransformer.rs"]
            mod vcf_pass_thru_text_transformer;
            #[path = "VCFPedigreeHeaderLine.rs"]
            mod vcf_pedigree_header_line;
            #[path = "VCFPercentEncodedTextTransformer.rs"]
            mod vcf_percent_encoded_text_transformer;
            #[path = "VCFReader.rs"]
            mod vcf_reader;
            #[path = "VCFRecordCodec.rs"]
            mod vcf_record_codec;
            #[path = "VCFSampleHeaderLine.rs"]
            mod vcf_sample_header_line;
            #[path = "VCFSimpleHeaderLine.rs"]
            mod vcf_simple_header_line;
            #[path = "VCFSiteReader.rs"]
            mod vcf_site_reader;
            #[path = "VCFStandardHeaderLines.rs"]
            mod vcf_standard_header_lines;
            #[path = "VCFTextTransformer.rs"]
            mod vcf_text_transformer;
            #[path = "VCFUtils.rs"]
            mod vcf_utils;
            #[path = "VCFIDHeaderLine.rs"]
            mod vcfid_header_line;

            pub use abstract_vcf_codec::{AbstractVCFCodec, VCFCodecError};
            pub use vcf3_codec::VCF3Codec;
            pub use vcf_alt_header_line::VCFAltHeaderLine;
            pub use vcf_codec::VCFCodec;
            pub(crate) use vcf_codec::{decode_text, describe_record, VCFSiteInfo};
            pub use vcf_codec::{
                VCFCallBlock, VCFCallRecord, VCFPlainSite, VCFProjectedInfo, VCFReferenceBlock,
                VCFSelectedSamples, VCFSiteRecord, VCFStreamRecord,
            };
            pub use vcf_compound_header_line::{
                SupportedHeaderLineType, VCFCompoundHeaderLine, VCFFieldCount,
            };
            pub use vcf_constants::VCFConstants;
            pub use vcf_contig_header_line::VCFContigHeaderLine;
            pub use vcf_encoder::{VCFEncoder, VCFEncoderError};
            #[doc(hidden)]
            pub use vcf_file_reader::BCFCopyReader;
            pub use vcf_file_reader::{
                VCFCallsReader, VCFFileReader, VCFStreamCursor, VCFStreamReader,
            };
            pub use vcf_filter_header_line::VCFFilterHeaderLine;
            pub use vcf_format_header_line::VCFFormatHeaderLine;
            pub use vcf_header::{VCFHeader, VCFMetadataLine, HEADER_FIELDS};
            pub use vcf_header_line::{VCFHeaderFields, VCFHeaderLine, VCFHeaderLineError};
            pub use vcf_header_line_count::VCFHeaderLineCount;
            pub use vcf_header_line_translator::{
                VCF3Parser, VCF4Parser, VCFHeaderLineTranslator, VCFLineParser,
            };
            pub use vcf_header_line_type::VCFHeaderLineType;
            pub use vcf_header_version::{VCFHeaderVersion, VCFHeaderVersionError};
            pub use vcf_info_header_line::VCFInfoHeaderLine;
            pub use vcf_iterator::VCFIterator;
            pub(crate) use vcf_iterator_builder::Stream;
            pub use vcf_iterator_builder::VCFIteratorBuilder;
            pub use vcf_meta_header_line::VCFMetaHeaderLine;
            pub use vcf_pass_thru_text_transformer::VCFPassThruTextTransformer;
            pub use vcf_pedigree_header_line::VCFPedigreeHeaderLine;
            pub use vcf_percent_encoded_text_transformer::VCFPercentEncodedTextTransformer;
            pub use vcf_reader::VCFReader;
            pub use vcf_record_codec::{VCFRecordCodec, VCFRecordOutput};
            pub use vcf_sample_header_line::VCFSampleHeaderLine;
            pub use vcf_simple_header_line::VCFSimpleHeaderLine;
            pub use vcf_site_reader::{VCFSiteReader, VariantSite};
            pub use vcf_standard_header_lines::{VCFStandardHeaderLines, VCFStandardRegistry};
            pub use vcf_text_transformer::VCFTextTransformer;
            pub use vcf_utils::{TemporaryIndexedVcf, VCFUtils, VCFUtilsError};
            pub use vcfid_header_line::VCFIDHeaderLine;
        }
    }
}

// Binary names, class flags and direct parents from HTSJDK 5.0.0 declarations.
// Only declarations belonging to modules present in this build are included.
const HTSJDK_TYPE_CATALOG: &str = "9729 htsjdk.annotations.BetaAPI java.lang.Object java.lang.annotation.Annotation
9729 htsjdk.annotations.InternalAPI java.lang.Object java.lang.annotation.Annotation
33 htsjdk.beta.codecs.hapref.fasta.FASTACodecV1_0 java.lang.Object htsjdk.beta.plugin.hapref.HaploidReferenceCodec
32 htsjdk.beta.codecs.hapref.fasta.FASTADecoderV1_0$1 java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.beta.codecs.hapref.fasta.FASTADecoderV1_0 java.lang.Object htsjdk.beta.plugin.hapref.HaploidReferenceDecoder
5632 htsjdk.beta.codecs.package-info java.lang.Object
49 htsjdk.beta.codecs.reads.ReadsCodecUtils java.lang.Object
1057 htsjdk.beta.codecs.reads.bam.BAMCodec java.lang.Object htsjdk.beta.plugin.reads.ReadsCodec
1057 htsjdk.beta.codecs.reads.bam.BAMDecoder java.lang.Object htsjdk.beta.plugin.reads.ReadsDecoder
33 htsjdk.beta.codecs.reads.bam.BAMDecoderOptions java.lang.Object
1057 htsjdk.beta.codecs.reads.bam.BAMEncoder java.lang.Object htsjdk.beta.plugin.reads.ReadsEncoder
33 htsjdk.beta.codecs.reads.bam.BAMEncoderOptions java.lang.Object
33 htsjdk.beta.codecs.reads.bam.bamV1_0.BAMCodecV1_0 htsjdk.beta.codecs.reads.bam.BAMCodec
33 htsjdk.beta.codecs.reads.bam.bamV1_0.BAMDecoderV1_0 htsjdk.beta.codecs.reads.bam.BAMDecoder
33 htsjdk.beta.codecs.reads.bam.bamV1_0.BAMEncoderV1_0 htsjdk.beta.codecs.reads.bam.BAMEncoder
1057 htsjdk.beta.codecs.reads.cram.CRAMCodec java.lang.Object htsjdk.beta.plugin.reads.ReadsCodec
32 htsjdk.beta.codecs.reads.cram.CRAMDecoder$CloseableIteratorMonitor java.lang.Object htsjdk.samtools.util.CloseableIterator
1057 htsjdk.beta.codecs.reads.cram.CRAMDecoder java.lang.Object htsjdk.beta.plugin.reads.ReadsDecoder
33 htsjdk.beta.codecs.reads.cram.CRAMDecoderOptions java.lang.Object
1057 htsjdk.beta.codecs.reads.cram.CRAMEncoder java.lang.Object htsjdk.beta.plugin.reads.ReadsEncoder
33 htsjdk.beta.codecs.reads.cram.CRAMEncoderOptions java.lang.Object
33 htsjdk.beta.codecs.reads.cram.cramV2_1.CRAMCodecV2_1 htsjdk.beta.codecs.reads.cram.CRAMCodec
33 htsjdk.beta.codecs.reads.cram.cramV2_1.CRAMDecoderV2_1 htsjdk.beta.codecs.reads.cram.CRAMDecoder
33 htsjdk.beta.codecs.reads.cram.cramV2_1.CRAMEncoderV2_1 htsjdk.beta.codecs.reads.cram.CRAMEncoder
33 htsjdk.beta.codecs.reads.cram.cramV3_0.CRAMCodecV3_0 htsjdk.beta.codecs.reads.cram.CRAMCodec
33 htsjdk.beta.codecs.reads.cram.cramV3_0.CRAMDecoderV3_0 htsjdk.beta.codecs.reads.cram.CRAMDecoder
33 htsjdk.beta.codecs.reads.cram.cramV3_0.CRAMEncoderV3_0 htsjdk.beta.codecs.reads.cram.CRAMEncoder
33 htsjdk.beta.codecs.reads.cram.cramV3_1.CRAMCodecV3_1 htsjdk.beta.codecs.reads.cram.CRAMCodec
33 htsjdk.beta.codecs.reads.cram.cramV3_1.CRAMDecoderV3_1 htsjdk.beta.codecs.reads.cram.CRAMDecoder
33 htsjdk.beta.codecs.reads.cram.cramV3_1.CRAMEncoderV3_1 htsjdk.beta.codecs.reads.cram.CRAMEncoder
1057 htsjdk.beta.codecs.reads.htsget.HtsgetBAMCodec java.lang.Object htsjdk.beta.plugin.reads.ReadsCodec
1057 htsjdk.beta.codecs.reads.htsget.HtsgetBAMDecoder java.lang.Object htsjdk.beta.plugin.reads.ReadsDecoder
33 htsjdk.beta.codecs.reads.htsget.htsgetBAMV1_2.HtsgetBAMCodecV1_2 htsjdk.beta.codecs.reads.htsget.HtsgetBAMCodec
33 htsjdk.beta.codecs.reads.htsget.htsgetBAMV1_2.HtsgetBAMDecoderV1_2 htsjdk.beta.codecs.reads.htsget.HtsgetBAMDecoder
1057 htsjdk.beta.codecs.reads.sam.SAMCodec java.lang.Object htsjdk.beta.plugin.reads.ReadsCodec
1057 htsjdk.beta.codecs.reads.sam.SAMDecoder java.lang.Object htsjdk.beta.plugin.reads.ReadsDecoder
1057 htsjdk.beta.codecs.reads.sam.SAMEncoder java.lang.Object htsjdk.beta.plugin.reads.ReadsEncoder
33 htsjdk.beta.codecs.reads.sam.samV1_0.SAMCodecV1_0 htsjdk.beta.codecs.reads.sam.SAMCodec
33 htsjdk.beta.codecs.reads.sam.samV1_0.SAMDecoderV1_0 htsjdk.beta.codecs.reads.sam.SAMDecoder
33 htsjdk.beta.codecs.reads.sam.samV1_0.SAMEncoderV1_0 htsjdk.beta.codecs.reads.sam.SAMEncoder
32 htsjdk.beta.codecs.variants.vcf.VCFCodec$1 java.util.HashSet
1057 htsjdk.beta.codecs.variants.vcf.VCFCodec java.lang.Object htsjdk.beta.plugin.variants.VariantsCodec
1057 htsjdk.beta.codecs.variants.vcf.VCFDecoder java.lang.Object htsjdk.beta.plugin.variants.VariantsDecoder
1057 htsjdk.beta.codecs.variants.vcf.VCFEncoder java.lang.Object htsjdk.beta.plugin.variants.VariantsEncoder
33 htsjdk.beta.codecs.variants.vcf.VariantsCodecUtils java.lang.Object
33 htsjdk.beta.codecs.variants.vcf.vcfv3_2.VCFCodecV3_2 htsjdk.beta.codecs.variants.vcf.VCFCodec
33 htsjdk.beta.codecs.variants.vcf.vcfv3_2.VCFDecoderV3_2 htsjdk.beta.codecs.variants.vcf.VCFDecoder
33 htsjdk.beta.codecs.variants.vcf.vcfv3_2.VCFEncoderV3_2 htsjdk.beta.codecs.variants.vcf.VCFEncoder
33 htsjdk.beta.codecs.variants.vcf.vcfv3_3.VCFCodecV3_3 htsjdk.beta.codecs.variants.vcf.VCFCodec
33 htsjdk.beta.codecs.variants.vcf.vcfv3_3.VCFDecoderV3_3 htsjdk.beta.codecs.variants.vcf.VCFDecoder
33 htsjdk.beta.codecs.variants.vcf.vcfv3_3.VCFEncoderV3_3 htsjdk.beta.codecs.variants.vcf.VCFEncoder
33 htsjdk.beta.codecs.variants.vcf.vcfv4_0.VCFCodecV4_0 htsjdk.beta.codecs.variants.vcf.VCFCodec
33 htsjdk.beta.codecs.variants.vcf.vcfv4_0.VCFDecoderV4_0 htsjdk.beta.codecs.variants.vcf.VCFDecoder
33 htsjdk.beta.codecs.variants.vcf.vcfv4_0.VCFEncoderV4_0 htsjdk.beta.codecs.variants.vcf.VCFEncoder
33 htsjdk.beta.codecs.variants.vcf.vcfv4_1.VCFCodecV4_1 htsjdk.beta.codecs.variants.vcf.VCFCodec
33 htsjdk.beta.codecs.variants.vcf.vcfv4_1.VCFDecoderV4_1 htsjdk.beta.codecs.variants.vcf.VCFDecoder
33 htsjdk.beta.codecs.variants.vcf.vcfv4_1.VCFEncoderV4_1 htsjdk.beta.codecs.variants.vcf.VCFEncoder
33 htsjdk.beta.codecs.variants.vcf.vcfv4_2.VCFCodecV4_2 htsjdk.beta.codecs.variants.vcf.VCFCodec
33 htsjdk.beta.codecs.variants.vcf.vcfv4_2.VCFDecoderV4_2 htsjdk.beta.codecs.variants.vcf.VCFDecoder
33 htsjdk.beta.codecs.variants.vcf.vcfv4_2.VCFEncoderV4_2 htsjdk.beta.codecs.variants.vcf.VCFEncoder
33 htsjdk.beta.codecs.variants.vcf.vcfv4_3.VCFCodecV4_3 htsjdk.beta.codecs.variants.vcf.VCFCodec
33 htsjdk.beta.codecs.variants.vcf.vcfv4_3.VCFDecoderV4_3 htsjdk.beta.codecs.variants.vcf.VCFDecoder
33 htsjdk.beta.exception.HtsjdkException java.lang.RuntimeException
33 htsjdk.beta.exception.HtsjdkIOException htsjdk.beta.exception.HtsjdkException
33 htsjdk.beta.exception.HtsjdkPluginException htsjdk.beta.exception.HtsjdkException
33 htsjdk.beta.exception.HtsjdkUnsupportedOperationException htsjdk.beta.exception.HtsjdkPluginException
5632 htsjdk.beta.exception.package-info java.lang.Object
33 htsjdk.beta.io.IOPathUtils java.lang.Object
33 htsjdk.beta.io.bundle.Bundle java.lang.Object java.lang.Iterable java.io.Serializable
49 htsjdk.beta.io.bundle.BundleBuilder java.lang.Object
33 htsjdk.beta.io.bundle.BundleJSON java.lang.Object
1537 htsjdk.beta.io.bundle.BundleResource java.lang.Object
1057 htsjdk.beta.io.bundle.BundleResourceBase java.lang.Object htsjdk.beta.io.bundle.BundleResource java.io.Serializable
33 htsjdk.beta.io.bundle.BundleResourceType java.lang.Object
33 htsjdk.beta.io.bundle.IOPathResource htsjdk.beta.io.bundle.BundleResourceBase java.io.Serializable
33 htsjdk.beta.io.bundle.InputStreamResource htsjdk.beta.io.bundle.BundleResourceBase
33 htsjdk.beta.io.bundle.OutputStreamResource htsjdk.beta.io.bundle.BundleResourceBase
33 htsjdk.beta.io.bundle.SeekableStreamResource htsjdk.beta.io.bundle.InputStreamResource
49 htsjdk.beta.io.bundle.SignatureStream java.io.ByteArrayInputStream
5632 htsjdk.beta.io.package-info java.lang.Object
5632 htsjdk.beta.package-info java.lang.Object
1537 htsjdk.beta.plugin.HtsCodec java.lang.Object htsjdk.beta.plugin.Upgradeable
16433 htsjdk.beta.plugin.HtsContentType java.lang.Enum
1537 htsjdk.beta.plugin.HtsDecoder java.lang.Object htsjdk.beta.plugin.interval.HtsQuery java.io.Closeable
1537 htsjdk.beta.plugin.HtsDecoderOptions java.lang.Object
1537 htsjdk.beta.plugin.HtsEncoder java.lang.Object java.io.Closeable
1537 htsjdk.beta.plugin.HtsEncoderOptions java.lang.Object
1537 htsjdk.beta.plugin.HtsHeader java.lang.Object
1537 htsjdk.beta.plugin.HtsRecord java.lang.Object
33 htsjdk.beta.plugin.HtsVersion java.lang.Object java.lang.Comparable
33 htsjdk.beta.plugin.IOUtils java.lang.Object
1537 htsjdk.beta.plugin.Upgradeable java.lang.Object
33 htsjdk.beta.plugin.hapref.HapRefDecoderOptions java.lang.Object htsjdk.beta.plugin.HtsDecoderOptions
1537 htsjdk.beta.plugin.hapref.HaploidReferenceCodec java.lang.Object htsjdk.beta.plugin.HtsCodec
1537 htsjdk.beta.plugin.hapref.HaploidReferenceDecoder java.lang.Object htsjdk.beta.plugin.HtsDecoder
33 htsjdk.beta.plugin.hapref.HaploidReferenceDecoderOptions java.lang.Object htsjdk.beta.plugin.HtsDecoderOptions
1537 htsjdk.beta.plugin.hapref.HaploidReferenceEncoder java.lang.Object htsjdk.beta.plugin.HtsEncoder
33 htsjdk.beta.plugin.hapref.HaploidReferenceEncoderOptions java.lang.Object htsjdk.beta.plugin.HtsEncoderOptions
33 htsjdk.beta.plugin.hapref.HaploidReferenceFormats java.lang.Object
1537 htsjdk.beta.plugin.interval.HtsInterval java.lang.Object
32 htsjdk.beta.plugin.interval.HtsIntervalUtils$1 java.lang.Object htsjdk.samtools.util.Locatable
33 htsjdk.beta.plugin.interval.HtsIntervalUtils java.lang.Object
1537 htsjdk.beta.plugin.interval.HtsQuery java.lang.Object java.lang.Iterable
33 htsjdk.beta.plugin.interval.HtsQueryInterval java.lang.Object htsjdk.beta.plugin.interval.HtsInterval
16433 htsjdk.beta.plugin.interval.HtsQueryRule java.lang.Enum
5632 htsjdk.beta.plugin.package-info java.lang.Object
33 htsjdk.beta.plugin.reads.ReadsBundle htsjdk.beta.io.bundle.Bundle java.io.Serializable
1537 htsjdk.beta.plugin.reads.ReadsCodec java.lang.Object htsjdk.beta.plugin.HtsCodec
1537 htsjdk.beta.plugin.reads.ReadsDecoder java.lang.Object htsjdk.beta.plugin.HtsDecoder htsjdk.beta.plugin.reads.ReadsQuery
33 htsjdk.beta.plugin.reads.ReadsDecoderOptions java.lang.Object htsjdk.beta.plugin.HtsDecoderOptions
1537 htsjdk.beta.plugin.reads.ReadsEncoder java.lang.Object htsjdk.beta.plugin.HtsEncoder
33 htsjdk.beta.plugin.reads.ReadsEncoderOptions java.lang.Object htsjdk.beta.plugin.HtsEncoderOptions
33 htsjdk.beta.plugin.reads.ReadsFormats java.lang.Object
1537 htsjdk.beta.plugin.reads.ReadsQuery java.lang.Object
33 htsjdk.beta.plugin.registry.HaploidReferenceResolver htsjdk.beta.plugin.registry.HtsCodecResolver
4128 htsjdk.beta.plugin.registry.HtsCodecRegistry$1 java.lang.Object
33 htsjdk.beta.plugin.registry.HtsCodecRegistry java.lang.Object
33 htsjdk.beta.plugin.registry.HtsCodecResolver java.lang.Object
33 htsjdk.beta.plugin.registry.HtsDefaultRegistry java.lang.Object
33 htsjdk.beta.plugin.registry.ReadsResolver htsjdk.beta.plugin.registry.HtsCodecResolver
33 htsjdk.beta.plugin.registry.VariantsResolver htsjdk.beta.plugin.registry.HtsCodecResolver
33 htsjdk.beta.plugin.variants.VariantsBundle htsjdk.beta.io.bundle.Bundle java.io.Serializable
1537 htsjdk.beta.plugin.variants.VariantsCodec java.lang.Object htsjdk.beta.plugin.HtsCodec
1537 htsjdk.beta.plugin.variants.VariantsDecoder java.lang.Object htsjdk.beta.plugin.HtsDecoder
33 htsjdk.beta.plugin.variants.VariantsDecoderOptions java.lang.Object htsjdk.beta.plugin.HtsDecoderOptions
1537 htsjdk.beta.plugin.variants.VariantsEncoder java.lang.Object htsjdk.beta.plugin.HtsEncoder
33 htsjdk.beta.plugin.variants.VariantsEncoderOptions java.lang.Object htsjdk.beta.plugin.HtsEncoderOptions
33 htsjdk.beta.plugin.variants.VariantsFormats java.lang.Object
32 htsjdk.io.AsyncWriterPool$PooledWriter java.lang.Object htsjdk.io.Writer
33 htsjdk.io.AsyncWriterPool java.lang.Object java.io.Closeable
33 htsjdk.io.HtsPath java.lang.Object htsjdk.io.IOPath java.io.Serializable
1537 htsjdk.io.IOPath java.lang.Object
1537 htsjdk.io.Writer java.lang.Object java.io.Closeable
1057 htsjdk.samtools.AbstractBAMFileIndex java.lang.Object htsjdk.samtools.BAMIndex
1057 htsjdk.samtools.AbstractSAMHeaderRecord java.lang.Object java.io.Serializable
33 htsjdk.samtools.AlignmentBlock java.lang.Object java.io.Serializable
32 htsjdk.samtools.AsyncSAMFileWriter htsjdk.samtools.util.AbstractAsyncWriter htsjdk.samtools.SAMFileWriter
32 htsjdk.samtools.BAMFileConstants java.lang.Object
4128 htsjdk.samtools.BAMFileReader$1 java.lang.Object
1056 htsjdk.samtools.BAMFileReader$AbstractBamIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
32 htsjdk.samtools.BAMFileReader$BAMFileIndexIterator htsjdk.samtools.BAMFileReader$BAMFileIterator
32 htsjdk.samtools.BAMFileReader$BAMFileIndexUnmappedIterator htsjdk.samtools.BAMFileReader$BAMFileIterator
32 htsjdk.samtools.BAMFileReader$BAMFileIterator htsjdk.samtools.BAMFileReader$AbstractBamIterator
33 htsjdk.samtools.BAMFileReader$BAMQueryFilteringIterator htsjdk.samtools.BAMFileReader$AbstractBamIterator
32 htsjdk.samtools.BAMFileReader$EmptyBamIterator htsjdk.samtools.BAMFileReader$AbstractBamIterator
33 htsjdk.samtools.BAMFileReader htsjdk.samtools.SamReader$ReaderImplementation
33 htsjdk.samtools.BAMFileSpan java.lang.Object htsjdk.samtools.SAMFileSpan java.io.Serializable
33 htsjdk.samtools.BAMFileWriter htsjdk.samtools.SAMFileWriterImpl
1537 htsjdk.samtools.BAMIndex java.lang.Object java.io.Closeable
32 htsjdk.samtools.BAMIndexContent htsjdk.samtools.BinningIndexContent
49 htsjdk.samtools.BAMIndexMerger htsjdk.samtools.IndexMerger
33 htsjdk.samtools.BAMIndexMetaData java.lang.Object
1536 htsjdk.samtools.BAMIndexWriter java.lang.Object java.io.Closeable
32 htsjdk.samtools.BAMIndexer$BAMIndexBuilder$1 java.lang.Object htsjdk.samtools.BinningIndexBuilder$FeatureToBeIndexed
32 htsjdk.samtools.BAMIndexer$BAMIndexBuilder java.lang.Object
33 htsjdk.samtools.BAMIndexer java.lang.Object
16433 htsjdk.samtools.BAMIteratorFilter$FilteringIteratorState java.lang.Enum
16433 htsjdk.samtools.BAMIteratorFilter$IntervalComparison java.lang.Enum
1536 htsjdk.samtools.BAMIteratorFilter java.lang.Object
4128 htsjdk.samtools.BAMQueryMultipleIntervalsIteratorFilter$1 java.lang.Object
33 htsjdk.samtools.BAMQueryMultipleIntervalsIteratorFilter java.lang.Object htsjdk.samtools.BAMIteratorFilter
33 htsjdk.samtools.BAMRecord htsjdk.samtools.SAMRecord
33 htsjdk.samtools.BAMRecordCodec java.lang.Object htsjdk.samtools.util.SortingCollection$Codec
49 htsjdk.samtools.BAMSBIIndexer java.lang.Object
33 htsjdk.samtools.BAMStartingAtIteratorFilter java.lang.Object htsjdk.samtools.BAMIteratorFilter
33 htsjdk.samtools.BAMStreamWriter java.lang.Object
33 htsjdk.samtools.BamConverter java.lang.Object
33 htsjdk.samtools.BamFileIoUtils java.lang.Object
16433 htsjdk.samtools.BamIndexValidator$IndexValidationStringency java.lang.Enum
33 htsjdk.samtools.BamIndexValidator java.lang.Object
33 htsjdk.samtools.Bin java.lang.Object java.lang.Comparable
32 htsjdk.samtools.BinList$BinIterator java.lang.Object java.util.Iterator
33 htsjdk.samtools.BinList java.lang.Object java.lang.Iterable
33 htsjdk.samtools.BinWithOffset htsjdk.samtools.Bin
32 htsjdk.samtools.BinaryBAMIndexWriter java.lang.Object htsjdk.samtools.BAMIndexWriter
32 htsjdk.samtools.BinaryCigarCodec java.lang.Object
33 htsjdk.samtools.BinaryTagCodec java.lang.Object
1537 htsjdk.samtools.BinningIndexBuilder$FeatureToBeIndexed java.lang.Object
33 htsjdk.samtools.BinningIndexBuilder java.lang.Object
32 htsjdk.samtools.BinningIndexContent$BinList$BinIterator java.lang.Object java.util.Iterator
33 htsjdk.samtools.BinningIndexContent$BinList java.lang.Object java.lang.Iterable
33 htsjdk.samtools.BinningIndexContent java.lang.Object
1537 htsjdk.samtools.BrowseableBAMIndex java.lang.Object htsjdk.samtools.BAMIndex
4128 htsjdk.samtools.CRAMBAIIndexer$1 java.lang.Object
32 htsjdk.samtools.CRAMBAIIndexer$CRAMBAIIndexBuilder java.lang.Object
33 htsjdk.samtools.CRAMBAIIndexer java.lang.Object htsjdk.samtools.CRAMIndexer
33 htsjdk.samtools.CRAMCRAIIndexer java.lang.Object htsjdk.samtools.CRAMIndexer
33 htsjdk.samtools.CRAMContainerStreamWriter java.lang.Object
32 htsjdk.samtools.CRAMFileReader$1 java.lang.Object htsjdk.samtools.SAMRecordIterator
4128 htsjdk.samtools.CRAMFileReader$2 java.lang.Object
32 htsjdk.samtools.CRAMFileReader$CRAMAlignmentStartIterator htsjdk.samtools.CRAMFileReader$CRAMIntervalIteratorBase
32 htsjdk.samtools.CRAMFileReader$CRAMIntervalIterator htsjdk.samtools.CRAMFileReader$CRAMIntervalIteratorBase
1056 htsjdk.samtools.CRAMFileReader$CRAMIntervalIteratorBase htsjdk.samtools.BAMQueryMultipleIntervalsIteratorFilter htsjdk.samtools.util.CloseableIterator
32 htsjdk.samtools.CRAMFileReader$DeferredCloseSeekableStream htsjdk.samtools.seekablestream.SeekableStream
33 htsjdk.samtools.CRAMFileReader htsjdk.samtools.SamReader$ReaderImplementation htsjdk.samtools.SamReader$Indexing java.lang.AutoCloseable
33 htsjdk.samtools.CRAMFileWriter htsjdk.samtools.SAMFileWriterImpl
1537 htsjdk.samtools.CRAMIndexer java.lang.Object
33 htsjdk.samtools.CRAMIterator java.lang.Object htsjdk.samtools.SAMRecordIterator java.io.Closeable
33 htsjdk.samtools.CSIIndex htsjdk.samtools.AbstractBAMFileIndex htsjdk.samtools.BrowseableBAMIndex
32 htsjdk.samtools.CachingBAMFileIndex htsjdk.samtools.AbstractBAMFileIndex htsjdk.samtools.BrowseableBAMIndex
32 htsjdk.samtools.CachingBamFileIndexOptimizedForMerging htsjdk.samtools.CachingBAMFileIndex
32 htsjdk.samtools.ChainedDownsamplingIterator htsjdk.samtools.HighAccuracyDownsamplingIterator
33 htsjdk.samtools.Chunk java.lang.Object java.lang.Cloneable java.io.Serializable java.lang.Comparable
4128 htsjdk.samtools.Cigar$1 java.lang.Object
33 htsjdk.samtools.Cigar java.lang.Object java.io.Serializable java.lang.Iterable
33 htsjdk.samtools.CigarElement java.lang.Object java.io.Serializable
4128 htsjdk.samtools.CigarOperator$1 java.lang.Object
16433 htsjdk.samtools.CigarOperator java.lang.Enum
32 htsjdk.samtools.ComparableSamRecordIterator htsjdk.samtools.util.PeekableIterator java.lang.Comparable
32 htsjdk.samtools.CompressedIndexFileBuffer java.lang.Object htsjdk.samtools.IndexFileBuffer
32 htsjdk.samtools.ConstantMemoryDownsamplingIterator htsjdk.samtools.DownsamplingIterator
1537 htsjdk.samtools.CoordinateSortedPairInfoMap$Codec java.lang.Object
32 htsjdk.samtools.CoordinateSortedPairInfoMap$MapIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.samtools.CoordinateSortedPairInfoMap java.lang.Object java.lang.Iterable
1537 htsjdk.samtools.CustomReaderFactory$ICustomReaderFactory java.lang.Object
33 htsjdk.samtools.CustomReaderFactory java.lang.Object
33 htsjdk.samtools.DefaultSAMRecordFactory java.lang.Object htsjdk.samtools.SAMRecordFactory
33 htsjdk.samtools.Defaults java.lang.Object
33 htsjdk.samtools.DiskBasedBAMFileIndex htsjdk.samtools.AbstractBAMFileIndex
1057 htsjdk.samtools.DownsamplingIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
4128 htsjdk.samtools.DownsamplingIteratorFactory$1 java.lang.Object
16433 htsjdk.samtools.DownsamplingIteratorFactory$Strategy java.lang.Enum
33 htsjdk.samtools.DownsamplingIteratorFactory java.lang.Object
4128 htsjdk.samtools.DuplicateScoringStrategy$1 java.lang.Object
16432 htsjdk.samtools.DuplicateScoringStrategy$Attr java.lang.Enum
16433 htsjdk.samtools.DuplicateScoringStrategy$ScoringStrategy java.lang.Enum
33 htsjdk.samtools.DuplicateScoringStrategy java.lang.Object
33 htsjdk.samtools.DuplicateSet java.lang.Object
33 htsjdk.samtools.DuplicateSetIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
32 htsjdk.samtools.FileInputResource$1 java.lang.Object java.util.function.Supplier
32 htsjdk.samtools.FileInputResource htsjdk.samtools.InputResource
33 htsjdk.samtools.FileTruncatedException htsjdk.samtools.SAMException
33 htsjdk.samtools.GenomicIndexUtil java.lang.Object
32 htsjdk.samtools.HighAccuracyDownsamplingIterator htsjdk.samtools.DownsamplingIterator
4128 htsjdk.samtools.HtsgetBAMFileReader$1 java.lang.Object
32 htsjdk.samtools.HtsgetBAMFileReader$BAMQueryChainingIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
32 htsjdk.samtools.HtsgetBAMFileReader$BAMQueryFilteringIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.samtools.HtsgetBAMFileReader$BAMQueryMultipleIntervalsIteratorFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
32 htsjdk.samtools.HtsgetBAMFileReader$ConsecutiveDuplicateRecordFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
32 htsjdk.samtools.HtsgetBAMFileReader$EmptyBamIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
32 htsjdk.samtools.HtsgetBAMFileReader$HtsgetBAMFileIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.samtools.HtsgetBAMFileReader htsjdk.samtools.SamReader$ReaderImplementation
32 htsjdk.samtools.HtsgetInputResource htsjdk.samtools.InputResource
1536 htsjdk.samtools.IndexFileBuffer java.lang.Object java.io.Closeable
32 htsjdk.samtools.IndexFileBufferFactory java.lang.Object
1057 htsjdk.samtools.IndexMerger java.lang.Object
32 htsjdk.samtools.IndexStreamBuffer java.lang.Object htsjdk.samtools.IndexFileBuffer
32 htsjdk.samtools.Indexer java.lang.Object java.lang.Runnable
4128 htsjdk.samtools.InputResource$1 java.lang.Object
16432 htsjdk.samtools.InputResource$Type java.lang.Enum
1056 htsjdk.samtools.InputResource java.lang.Object
32 htsjdk.samtools.InputStreamInputResource htsjdk.samtools.InputResource
33 htsjdk.samtools.LinearIndex java.lang.Object
32 htsjdk.samtools.MemoryMappedFileBuffer java.lang.Object htsjdk.samtools.IndexFileBuffer
32 htsjdk.samtools.MergingSamRecordIterator$1 java.lang.Object htsjdk.samtools.SAMRecordComparator
32 htsjdk.samtools.MergingSamRecordIterator$MergedSequenceDictionaryCoordinateOrderComparator htsjdk.samtools.SAMRecordCoordinateComparator
33 htsjdk.samtools.MergingSamRecordIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.samtools.NotPrimarySkippingIterator htsjdk.samtools.SecondaryAlignmentSkippingIterator
32 htsjdk.samtools.PathInputResource$1 java.lang.Object java.util.function.Supplier
32 htsjdk.samtools.PathInputResource htsjdk.samtools.InputResource
33 htsjdk.samtools.QueryInterval java.lang.Object java.lang.Comparable
32 htsjdk.samtools.RandomAccessFileBuffer java.lang.Object htsjdk.samtools.IndexFileBuffer
33 htsjdk.samtools.ReservedTagConstants java.lang.Object
33 htsjdk.samtools.SAMBinaryTagAndUnsignedArrayValue htsjdk.samtools.SAMBinaryTagAndValue
33 htsjdk.samtools.SAMBinaryTagAndValue java.lang.Object java.io.Serializable
33 htsjdk.samtools.SAMException java.lang.RuntimeException
16433 htsjdk.samtools.SAMFileHeader$GroupOrder java.lang.Enum
33 htsjdk.samtools.SAMFileHeader$PgIdGenerator java.lang.Object
16433 htsjdk.samtools.SAMFileHeader$SortOrder java.lang.Enum
33 htsjdk.samtools.SAMFileHeader htsjdk.samtools.AbstractSAMHeaderRecord htsjdk.beta.plugin.HtsHeader
33 htsjdk.samtools.SAMFileSource java.lang.Object
1537 htsjdk.samtools.SAMFileSpan java.lang.Object java.lang.Cloneable
1537 htsjdk.samtools.SAMFileWriter java.lang.Object java.io.Closeable
33 htsjdk.samtools.SAMFileWriterFactory java.lang.Object java.lang.Cloneable
1057 htsjdk.samtools.SAMFileWriterImpl java.lang.Object htsjdk.samtools.SAMFileWriter
16433 htsjdk.samtools.SAMFlag java.lang.Enum
33 htsjdk.samtools.SAMFormatException htsjdk.samtools.SAMException
33 htsjdk.samtools.SAMHeaderRecordComparator java.lang.Object java.util.Comparator java.io.Serializable
33 htsjdk.samtools.SAMLineParser java.lang.Object
33 htsjdk.samtools.SAMProgramRecord htsjdk.samtools.AbstractSAMHeaderRecord
16433 htsjdk.samtools.SAMReadGroupRecord$PlatformValue java.lang.Enum
33 htsjdk.samtools.SAMReadGroupRecord htsjdk.samtools.AbstractSAMHeaderRecord
33 htsjdk.samtools.SAMRecord$SAMTagAndValue java.lang.Object
33 htsjdk.samtools.SAMRecord java.lang.Object htsjdk.beta.plugin.HtsRecord java.lang.Cloneable htsjdk.samtools.util.Locatable java.io.Serializable
1537 htsjdk.samtools.SAMRecordComparator java.lang.Object java.util.Comparator
33 htsjdk.samtools.SAMRecordCoordinateComparator java.lang.Object htsjdk.samtools.SAMRecordComparator java.io.Serializable
16432 htsjdk.samtools.SAMRecordDuplicateComparator$Attr java.lang.Enum
33 htsjdk.samtools.SAMRecordDuplicateComparator java.lang.Object htsjdk.samtools.SAMRecordComparator java.io.Serializable
1537 htsjdk.samtools.SAMRecordFactory java.lang.Object
1537 htsjdk.samtools.SAMRecordIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.samtools.SAMRecordQueryHashComparator htsjdk.samtools.SAMRecordQueryNameComparator java.io.Serializable
33 htsjdk.samtools.SAMRecordQueryNameComparator java.lang.Object htsjdk.samtools.SAMRecordComparator java.io.Serializable
32 htsjdk.samtools.SAMRecordSetBuilder$1 java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.samtools.SAMRecordSetBuilder java.lang.Object java.lang.Iterable
33 htsjdk.samtools.SAMSequenceDictionary java.lang.Object htsjdk.beta.plugin.HtsHeader java.io.Serializable
33 htsjdk.samtools.SAMSequenceDictionaryCodec java.lang.Object
33 htsjdk.samtools.SAMSequenceRecord htsjdk.samtools.AbstractSAMHeaderRecord java.lang.Cloneable htsjdk.samtools.util.Locatable
4128 htsjdk.samtools.SAMSortOrderChecker$1 java.lang.Object
33 htsjdk.samtools.SAMSortOrderChecker java.lang.Object
16433 htsjdk.samtools.SAMTag java.lang.Enum
33 htsjdk.samtools.SAMTagUtil java.lang.Object
33 htsjdk.samtools.SAMTestUtil$SanityCheckFailedException java.lang.RuntimeException
33 htsjdk.samtools.SAMTestUtil java.lang.Object
4128 htsjdk.samtools.SAMTextHeaderCodec$1 java.lang.Object
16432 htsjdk.samtools.SAMTextHeaderCodec$HeaderRecordType java.lang.Enum
32 htsjdk.samtools.SAMTextHeaderCodec$ParsedHeaderLine java.lang.Object
33 htsjdk.samtools.SAMTextHeaderCodec java.lang.Object
32 htsjdk.samtools.SAMTextReader$RecordIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
32 htsjdk.samtools.SAMTextReader htsjdk.samtools.SamReader$ReaderImplementation
33 htsjdk.samtools.SAMTextWriter htsjdk.samtools.SAMFileWriterImpl
4128 htsjdk.samtools.SAMUtils$1 java.lang.Object
49 htsjdk.samtools.SAMUtils java.lang.Object
16433 htsjdk.samtools.SAMValidationError$Severity java.lang.Enum
16433 htsjdk.samtools.SAMValidationError$Type java.lang.Enum
33 htsjdk.samtools.SAMValidationError java.lang.Object java.io.Serializable
33 htsjdk.samtools.SBIIndex$Header java.lang.Object java.io.Serializable
49 htsjdk.samtools.SBIIndex java.lang.Object java.io.Serializable
49 htsjdk.samtools.SBIIndexMerger htsjdk.samtools.IndexMerger
49 htsjdk.samtools.SBIIndexWriter java.lang.Object
16433 htsjdk.samtools.SQTagUtil$SQBase java.lang.Enum
33 htsjdk.samtools.SQTagUtil java.lang.Object
32 htsjdk.samtools.SamFileHeaderMerger$1 java.lang.Object htsjdk.samtools.SamFileHeaderMerger$HeaderRecordFactory
32 htsjdk.samtools.SamFileHeaderMerger$2 java.lang.Object htsjdk.samtools.SamFileHeaderMerger$HeaderRecordFactory
32 htsjdk.samtools.SamFileHeaderMerger$3 java.lang.Object java.util.Comparator
32 htsjdk.samtools.SamFileHeaderMerger$HeaderRecordAndFileHeader java.lang.Object
1536 htsjdk.samtools.SamFileHeaderMerger$HeaderRecordFactory java.lang.Object
33 htsjdk.samtools.SamFileHeaderMerger java.lang.Object
4128 htsjdk.samtools.SamFileValidator$1 java.lang.Object
32 htsjdk.samtools.SamFileValidator$CoordinateSortedPairEndInfoMap$Codec java.lang.Object htsjdk.samtools.CoordinateSortedPairInfoMap$Codec
32 htsjdk.samtools.SamFileValidator$CoordinateSortedPairEndInfoMap java.lang.Object htsjdk.samtools.SamFileValidator$PairEndInfoMap
32 htsjdk.samtools.SamFileValidator$InMemoryPairEndInfoMap$1 java.lang.Object htsjdk.samtools.util.CloseableIterator
32 htsjdk.samtools.SamFileValidator$InMemoryPairEndInfoMap java.lang.Object htsjdk.samtools.SamFileValidator$PairEndInfoMap
32 htsjdk.samtools.SamFileValidator$MaxOutputExceededException htsjdk.samtools.SAMException
32 htsjdk.samtools.SamFileValidator$PairEndInfo java.lang.Object
1536 htsjdk.samtools.SamFileValidator$PairEndInfoMap java.lang.Object java.lang.Iterable
33 htsjdk.samtools.SamFileValidator$ValidationMetrics htsjdk.samtools.metrics.MetricBase
33 htsjdk.samtools.SamFileValidator java.lang.Object
33 htsjdk.samtools.SamFiles java.lang.Object
16432 htsjdk.samtools.SamFlagField$1 htsjdk.samtools.SamFlagField
16432 htsjdk.samtools.SamFlagField$2 htsjdk.samtools.SamFlagField
16432 htsjdk.samtools.SamFlagField$3 htsjdk.samtools.SamFlagField
16432 htsjdk.samtools.SamFlagField$4 htsjdk.samtools.SamFlagField
16432 htsjdk.samtools.SamFlagField$5 htsjdk.samtools.SamFlagField
17441 htsjdk.samtools.SamFlagField java.lang.Enum
16433 htsjdk.samtools.SamIndexes java.lang.Enum
33 htsjdk.samtools.SamInputResource java.lang.Object
16433 htsjdk.samtools.SamPairUtil$PairOrientation java.lang.Enum
33 htsjdk.samtools.SamPairUtil$SetMateInfoIterator htsjdk.samtools.util.PeekableIterator
33 htsjdk.samtools.SamPairUtil java.lang.Object
33 htsjdk.samtools.SamReader$AssertingIterator java.lang.Object htsjdk.samtools.SAMRecordIterator
1537 htsjdk.samtools.SamReader$Indexing java.lang.Object
1537 htsjdk.samtools.SamReader$PrimitiveSamReader java.lang.Object
33 htsjdk.samtools.SamReader$PrimitiveSamReaderToSamReaderAdapter java.lang.Object htsjdk.samtools.SamReader htsjdk.samtools.SamReader$Indexing
1057 htsjdk.samtools.SamReader$ReaderImplementation java.lang.Object htsjdk.samtools.SamReader$PrimitiveSamReader
32 htsjdk.samtools.SamReader$Type$TypeImpl htsjdk.samtools.SamReader$Type
1057 htsjdk.samtools.SamReader$Type java.lang.Object
1537 htsjdk.samtools.SamReader java.lang.Object java.lang.Iterable java.io.Closeable
16432 htsjdk.samtools.SamReaderFactory$Option$1 htsjdk.samtools.SamReaderFactory$Option
16432 htsjdk.samtools.SamReaderFactory$Option$2 htsjdk.samtools.SamReaderFactory$Option
16432 htsjdk.samtools.SamReaderFactory$Option$3 htsjdk.samtools.SamReaderFactory$Option
16432 htsjdk.samtools.SamReaderFactory$Option$4 htsjdk.samtools.SamReaderFactory$Option
16432 htsjdk.samtools.SamReaderFactory$Option$5 htsjdk.samtools.SamReaderFactory$Option
17441 htsjdk.samtools.SamReaderFactory$Option java.lang.Enum
32 htsjdk.samtools.SamReaderFactory$SamReaderFactoryImpl htsjdk.samtools.SamReaderFactory
1057 htsjdk.samtools.SamReaderFactory java.lang.Object
33 htsjdk.samtools.SamStreams java.lang.Object
33 htsjdk.samtools.SecondaryAlignmentSkippingIterator java.lang.Object
33 htsjdk.samtools.SecondaryOrSupplementarySkippingIterator java.lang.Object
32 htsjdk.samtools.SeekableStreamInputResource htsjdk.samtools.InputResource
32 htsjdk.samtools.StreamInflatingIndexingOutputStream java.io.OutputStream
33 htsjdk.samtools.TagValueAndUnsignedArrayFlag java.lang.Object
33 htsjdk.samtools.TextCigarCodec java.lang.Object
32 htsjdk.samtools.TextTagCodec$1 java.lang.Object java.util.Map$Entry
33 htsjdk.samtools.TextTagCodec java.lang.Object
32 htsjdk.samtools.TextualBAMIndexWriter java.lang.Object htsjdk.samtools.BAMIndexWriter
32 htsjdk.samtools.UrlInputResource$1 java.lang.Object java.util.function.Supplier
32 htsjdk.samtools.UrlInputResource htsjdk.samtools.InputResource
16433 htsjdk.samtools.ValidationStringency java.lang.Enum
33 htsjdk.samtools.apps.TimeChannel java.lang.Object
33 htsjdk.samtools.apps.TimeRandomAccessFile java.lang.Object
33 htsjdk.samtools.cram.BAIEntry java.lang.Object java.lang.Comparable
33 htsjdk.samtools.cram.CRAIEntry java.lang.Object java.lang.Comparable
33 htsjdk.samtools.cram.CRAIIndex java.lang.Object
49 htsjdk.samtools.cram.CRAIIndexMerger htsjdk.samtools.IndexMerger
33 htsjdk.samtools.cram.CRAMException htsjdk.samtools.SAMException
33 htsjdk.samtools.cram.CramComparison java.lang.Object
33 htsjdk.samtools.cram.CramConverter java.lang.Object
33 htsjdk.samtools.cram.CramStats java.lang.Object
33 htsjdk.samtools.cram.build.CRAMReferenceRegion java.lang.Object
32 htsjdk.samtools.cram.build.CompressionHeaderFactory$1 java.lang.Object java.util.Comparator
32 htsjdk.samtools.cram.build.CompressionHeaderFactory$2 java.lang.Object java.util.Comparator
32 htsjdk.samtools.cram.build.CompressionHeaderFactory$ByteSizeRange java.lang.Object
32 htsjdk.samtools.cram.build.CompressionHeaderFactory$EncodingDetails java.lang.Object
49 htsjdk.samtools.cram.build.CompressionHeaderFactory java.lang.Object
49 htsjdk.samtools.cram.build.ContainerFactory java.lang.Object
49 htsjdk.samtools.cram.build.CramContainerHeaderIterator htsjdk.samtools.cram.build.CramContainerIterator
33 htsjdk.samtools.cram.build.CramContainerIterator java.lang.Object java.util.Iterator java.io.Closeable
49 htsjdk.samtools.cram.build.CramIO java.lang.Object
32 htsjdk.samtools.cram.build.CramSpanContainerIterator$Boundary java.lang.Object java.util.Iterator
49 htsjdk.samtools.cram.build.CramSpanContainerIterator htsjdk.samtools.cram.build.CramContainerIterator
32 htsjdk.samtools.cram.build.SliceFactory$SliceStagingEntry java.lang.Object
49 htsjdk.samtools.cram.build.SliceFactory java.lang.Object
49 htsjdk.samtools.cram.build.Utils java.lang.Object
49 htsjdk.samtools.cram.common.CRAMVersion java.lang.Object java.lang.Comparable
32 htsjdk.samtools.cram.common.CramVersions$1 java.util.HashSet
49 htsjdk.samtools.cram.common.CramVersions java.lang.Object
49 htsjdk.samtools.cram.common.MutableInt java.lang.Object
49 htsjdk.samtools.cram.compression.BZIP2ExternalCompressor htsjdk.samtools.cram.compression.ExternalCompressor
33 htsjdk.samtools.cram.compression.CompressionUtils java.lang.Object
4128 htsjdk.samtools.cram.compression.ExternalCompressor$1 java.lang.Object
1057 htsjdk.samtools.cram.compression.ExternalCompressor java.lang.Object
49 htsjdk.samtools.cram.compression.GZIPExternalCompressor htsjdk.samtools.cram.compression.ExternalCompressor
49 htsjdk.samtools.cram.compression.LZMAExternalCompressor htsjdk.samtools.cram.compression.ExternalCompressor
49 htsjdk.samtools.cram.compression.RANS4x8ExternalCompressor htsjdk.samtools.cram.compression.ExternalCompressor
49 htsjdk.samtools.cram.compression.RANSNx16ExternalCompressor htsjdk.samtools.cram.compression.ExternalCompressor
49 htsjdk.samtools.cram.compression.RAWExternalCompressor htsjdk.samtools.cram.compression.ExternalCompressor
33 htsjdk.samtools.cram.compression.TrialCompressor htsjdk.samtools.cram.compression.ExternalCompressor
33 htsjdk.samtools.cram.compression.fqzcomp.FQZCompDecode java.lang.Object
32 htsjdk.samtools.cram.compression.fqzcomp.FQZCompEncode$EncoderParams java.lang.Object
33 htsjdk.samtools.cram.compression.fqzcomp.FQZCompEncode java.lang.Object
33 htsjdk.samtools.cram.compression.fqzcomp.FQZCompExternalCompressor htsjdk.samtools.cram.compression.ExternalCompressor
33 htsjdk.samtools.cram.compression.fqzcomp.FQZGlobalFlags java.lang.Object
33 htsjdk.samtools.cram.compression.fqzcomp.FQZModels java.lang.Object
33 htsjdk.samtools.cram.compression.fqzcomp.FQZParam java.lang.Object
33 htsjdk.samtools.cram.compression.fqzcomp.FQZParams java.lang.Object
33 htsjdk.samtools.cram.compression.fqzcomp.FQZState java.lang.Object
33 htsjdk.samtools.cram.compression.fqzcomp.FQZUtils java.lang.Object
33 htsjdk.samtools.cram.compression.nametokenisation.NameTokenisationDecode java.lang.Object
32 htsjdk.samtools.cram.compression.nametokenisation.NameTokenisationEncode$CompressedStream java.lang.Object
33 htsjdk.samtools.cram.compression.nametokenisation.NameTokenisationEncode java.lang.Object
33 htsjdk.samtools.cram.compression.nametokenisation.NameTokeniserExternalCompressor htsjdk.samtools.cram.compression.ExternalCompressor
33 htsjdk.samtools.cram.compression.nametokenisation.TokenStreams java.lang.Object
33 htsjdk.samtools.cram.compression.nametokenisation.tokens.EncodeToken$DupOrDiffToken htsjdk.samtools.cram.compression.nametokenisation.tokens.EncodeToken
33 htsjdk.samtools.cram.compression.nametokenisation.tokens.EncodeToken$EndToken htsjdk.samtools.cram.compression.nametokenisation.tokens.EncodeToken
33 htsjdk.samtools.cram.compression.nametokenisation.tokens.EncodeToken java.lang.Object
33 htsjdk.samtools.cram.compression.range.ByteModel java.lang.Object
49 htsjdk.samtools.cram.compression.range.Constants java.lang.Object
33 htsjdk.samtools.cram.compression.range.RangeCoder java.lang.Object
4128 htsjdk.samtools.cram.compression.range.RangeDecode$1 java.lang.Object
33 htsjdk.samtools.cram.compression.range.RangeDecode java.lang.Object
4128 htsjdk.samtools.cram.compression.range.RangeEncode$1 java.lang.Object
33 htsjdk.samtools.cram.compression.range.RangeEncode java.lang.Object
33 htsjdk.samtools.cram.compression.range.RangeExternalCompressor htsjdk.samtools.cram.compression.ExternalCompressor
16433 htsjdk.samtools.cram.compression.range.RangeParams$ORDER java.lang.Enum
33 htsjdk.samtools.cram.compression.range.RangeParams java.lang.Object
49 htsjdk.samtools.cram.compression.rans.Constants java.lang.Object
4128 htsjdk.samtools.cram.compression.rans.RANS4x8Decode$1 java.lang.Object
33 htsjdk.samtools.cram.compression.rans.RANS4x8Decode htsjdk.samtools.cram.compression.rans.RANSDecode
4128 htsjdk.samtools.cram.compression.rans.RANS4x8Encode$1 java.lang.Object
33 htsjdk.samtools.cram.compression.rans.RANS4x8Encode htsjdk.samtools.cram.compression.rans.RANSEncode
49 htsjdk.samtools.cram.compression.rans.RANS4x8Params java.lang.Object htsjdk.samtools.cram.compression.rans.RANSParams
1057 htsjdk.samtools.cram.compression.rans.RANSDecode java.lang.Object
49 htsjdk.samtools.cram.compression.rans.RANSDecodingSymbol java.lang.Object
1057 htsjdk.samtools.cram.compression.rans.RANSEncode java.lang.Object
49 htsjdk.samtools.cram.compression.rans.RANSEncodingSymbol java.lang.Object
4128 htsjdk.samtools.cram.compression.rans.RANSNx16Decode$1 java.lang.Object
33 htsjdk.samtools.cram.compression.rans.RANSNx16Decode htsjdk.samtools.cram.compression.rans.RANSDecode
4128 htsjdk.samtools.cram.compression.rans.RANSNx16Encode$1 java.lang.Object
33 htsjdk.samtools.cram.compression.rans.RANSNx16Encode htsjdk.samtools.cram.compression.rans.RANSEncode
49 htsjdk.samtools.cram.compression.rans.RANSNx16Params java.lang.Object htsjdk.samtools.cram.compression.rans.RANSParams
16433 htsjdk.samtools.cram.compression.rans.RANSParams$ORDER java.lang.Enum
1537 htsjdk.samtools.cram.compression.rans.RANSParams java.lang.Object
49 htsjdk.samtools.cram.compression.rans.Utils java.lang.Object
1056 htsjdk.samtools.cram.digest.AbstractSerialDigest java.lang.Object
48 htsjdk.samtools.cram.digest.ByteSumCombine java.lang.Object htsjdk.samtools.cram.digest.Combine
1536 htsjdk.samtools.cram.digest.Combine java.lang.Object
32 htsjdk.samtools.cram.digest.ContentDigests$Digester java.lang.Object
16432 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS$1 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS
16432 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS$2 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS
16432 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS$3 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS
16432 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS$4 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS
16432 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS$5 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS
16432 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS$6 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS
17441 htsjdk.samtools.cram.digest.ContentDigests$KNOWN_DIGESTS java.lang.Enum
49 htsjdk.samtools.cram.digest.ContentDigests java.lang.Object
48 htsjdk.samtools.cram.digest.Crc32Hasher htsjdk.samtools.cram.digest.AbstractSerialDigest
48 htsjdk.samtools.cram.digest.IntegerSumCombine java.lang.Object htsjdk.samtools.cram.digest.Combine
48 htsjdk.samtools.cram.digest.MessageDigestHasher htsjdk.samtools.cram.digest.AbstractSerialDigest
16432 htsjdk.samtools.cram.digest.SERIES$1 htsjdk.samtools.cram.digest.SERIES
16432 htsjdk.samtools.cram.digest.SERIES$2 htsjdk.samtools.cram.digest.SERIES
17440 htsjdk.samtools.cram.digest.SERIES java.lang.Enum
32 htsjdk.samtools.cram.encoding.ByteArrayLenCodec java.lang.Object htsjdk.samtools.cram.encoding.CRAMCodec
33 htsjdk.samtools.cram.encoding.ByteArrayLenEncoding htsjdk.samtools.cram.encoding.CRAMEncoding
1537 htsjdk.samtools.cram.encoding.CRAMCodec java.lang.Object
1057 htsjdk.samtools.cram.encoding.CRAMEncoding java.lang.Object
4128 htsjdk.samtools.cram.encoding.EncodingFactory$1 java.lang.Object
33 htsjdk.samtools.cram.encoding.EncodingFactory java.lang.Object
49 htsjdk.samtools.cram.encoding.core.BetaIntegerCodec htsjdk.samtools.cram.encoding.core.CoreCodec
49 htsjdk.samtools.cram.encoding.core.BetaIntegerEncoding htsjdk.samtools.cram.encoding.CRAMEncoding
48 htsjdk.samtools.cram.encoding.core.CanonicalHuffmanByteCodec htsjdk.samtools.cram.encoding.core.CoreCodec
49 htsjdk.samtools.cram.encoding.core.CanonicalHuffmanByteEncoding htsjdk.samtools.cram.encoding.CRAMEncoding
48 htsjdk.samtools.cram.encoding.core.CanonicalHuffmanIntegerCodec htsjdk.samtools.cram.encoding.core.CoreCodec
49 htsjdk.samtools.cram.encoding.core.CanonicalHuffmanIntegerEncoding htsjdk.samtools.cram.encoding.CRAMEncoding
1057 htsjdk.samtools.cram.encoding.core.CoreCodec java.lang.Object htsjdk.samtools.cram.encoding.CRAMCodec
48 htsjdk.samtools.cram.encoding.core.GammaIntegerCodec htsjdk.samtools.cram.encoding.core.CoreCodec
49 htsjdk.samtools.cram.encoding.core.GammaIntegerEncoding htsjdk.samtools.cram.encoding.CRAMEncoding
48 htsjdk.samtools.cram.encoding.core.SubexponentialIntegerCodec htsjdk.samtools.cram.encoding.core.CoreCodec
49 htsjdk.samtools.cram.encoding.core.SubexponentialIntegerEncoding htsjdk.samtools.cram.encoding.CRAMEncoding
1056 htsjdk.samtools.cram.encoding.core.experimental.ExperimentalCodec htsjdk.samtools.cram.encoding.core.CoreCodec
1056 htsjdk.samtools.cram.encoding.core.experimental.ExperimentalEncoding htsjdk.samtools.cram.encoding.CRAMEncoding
32 htsjdk.samtools.cram.encoding.core.experimental.GolombIntegerCodec htsjdk.samtools.cram.encoding.core.experimental.ExperimentalCodec
49 htsjdk.samtools.cram.encoding.core.experimental.GolombIntegerEncoding htsjdk.samtools.cram.encoding.core.experimental.ExperimentalEncoding
32 htsjdk.samtools.cram.encoding.core.experimental.GolombLongCodec htsjdk.samtools.cram.encoding.core.experimental.ExperimentalCodec
49 htsjdk.samtools.cram.encoding.core.experimental.GolombLongEncoding htsjdk.samtools.cram.encoding.core.experimental.ExperimentalEncoding
32 htsjdk.samtools.cram.encoding.core.experimental.GolombRiceIntegerCodec htsjdk.samtools.cram.encoding.core.experimental.ExperimentalCodec
49 htsjdk.samtools.cram.encoding.core.experimental.GolombRiceIntegerEncoding htsjdk.samtools.cram.encoding.core.experimental.ExperimentalEncoding
49 htsjdk.samtools.cram.encoding.core.huffmanUtils.HuffmanBitCode java.lang.Object
49 htsjdk.samtools.cram.encoding.core.huffmanUtils.HuffmanCanoncialCodeGenerator java.lang.Object
48 htsjdk.samtools.cram.encoding.core.huffmanUtils.HuffmanLeaf htsjdk.samtools.cram.encoding.core.huffmanUtils.HuffmanTree
32 htsjdk.samtools.cram.encoding.core.huffmanUtils.HuffmanNode htsjdk.samtools.cram.encoding.core.huffmanUtils.HuffmanTree
49 htsjdk.samtools.cram.encoding.core.huffmanUtils.HuffmanParams java.lang.Object
33 htsjdk.samtools.cram.encoding.core.huffmanUtils.HuffmanParamsCalculator java.lang.Object
1056 htsjdk.samtools.cram.encoding.core.huffmanUtils.HuffmanTree java.lang.Object java.lang.Comparable
48 htsjdk.samtools.cram.encoding.external.ByteArrayStopCodec htsjdk.samtools.cram.encoding.external.ExternalCodec
49 htsjdk.samtools.cram.encoding.external.ByteArrayStopEncoding htsjdk.samtools.cram.encoding.CRAMEncoding
49 htsjdk.samtools.cram.encoding.external.ExternalByteArrayCodec htsjdk.samtools.cram.encoding.external.ExternalCodec
49 htsjdk.samtools.cram.encoding.external.ExternalByteArrayEncoding htsjdk.samtools.cram.encoding.external.ExternalEncoding
48 htsjdk.samtools.cram.encoding.external.ExternalByteCodec htsjdk.samtools.cram.encoding.external.ExternalCodec
49 htsjdk.samtools.cram.encoding.external.ExternalByteEncoding htsjdk.samtools.cram.encoding.external.ExternalEncoding
1056 htsjdk.samtools.cram.encoding.external.ExternalCodec java.lang.Object htsjdk.samtools.cram.encoding.CRAMCodec
1057 htsjdk.samtools.cram.encoding.external.ExternalEncoding htsjdk.samtools.cram.encoding.CRAMEncoding
48 htsjdk.samtools.cram.encoding.external.ExternalIntegerCodec htsjdk.samtools.cram.encoding.external.ExternalCodec
49 htsjdk.samtools.cram.encoding.external.ExternalIntegerEncoding htsjdk.samtools.cram.encoding.external.ExternalEncoding
48 htsjdk.samtools.cram.encoding.external.ExternalLongCodec htsjdk.samtools.cram.encoding.external.ExternalCodec
49 htsjdk.samtools.cram.encoding.external.ExternalLongEncoding htsjdk.samtools.cram.encoding.external.ExternalEncoding
49 htsjdk.samtools.cram.encoding.reader.CramRecordReader java.lang.Object
49 htsjdk.samtools.cram.encoding.reader.DataSeriesReader java.lang.Object
49 htsjdk.samtools.cram.encoding.readfeatures.BaseQualityScore java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
49 htsjdk.samtools.cram.encoding.readfeatures.Bases java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
49 htsjdk.samtools.cram.encoding.readfeatures.Deletion java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
33 htsjdk.samtools.cram.encoding.readfeatures.HardClip java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
33 htsjdk.samtools.cram.encoding.readfeatures.InsertBase java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
33 htsjdk.samtools.cram.encoding.readfeatures.Insertion java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
33 htsjdk.samtools.cram.encoding.readfeatures.Padding java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
33 htsjdk.samtools.cram.encoding.readfeatures.ReadBase java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
1537 htsjdk.samtools.cram.encoding.readfeatures.ReadFeature java.lang.Object
33 htsjdk.samtools.cram.encoding.readfeatures.RefSkip java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
33 htsjdk.samtools.cram.encoding.readfeatures.Scores java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
33 htsjdk.samtools.cram.encoding.readfeatures.SoftClip java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
33 htsjdk.samtools.cram.encoding.readfeatures.Substitution java.lang.Object java.io.Serializable htsjdk.samtools.cram.encoding.readfeatures.ReadFeature
33 htsjdk.samtools.cram.encoding.writer.CramRecordWriter java.lang.Object
33 htsjdk.samtools.cram.encoding.writer.DataSeriesWriter java.lang.Object
1537 htsjdk.samtools.cram.io.BitInputStream java.lang.Object java.io.Closeable
1537 htsjdk.samtools.cram.io.BitOutputStream java.lang.Object java.io.Closeable java.io.Flushable
49 htsjdk.samtools.cram.io.CRAMByteReader java.lang.Object
49 htsjdk.samtools.cram.io.CRAMByteWriter java.lang.Object
33 htsjdk.samtools.cram.io.CRC32InputStream java.io.InputStream
33 htsjdk.samtools.cram.io.CRC32OutputStream java.io.FilterOutputStream
33 htsjdk.samtools.cram.io.CountingInputStream java.io.InputStream
33 htsjdk.samtools.cram.io.CramInt java.lang.Object
33 htsjdk.samtools.cram.io.CramIntArray java.lang.Object
33 htsjdk.samtools.cram.io.DefaultBitInputStream java.io.DataInputStream htsjdk.samtools.cram.io.BitInputStream
33 htsjdk.samtools.cram.io.DefaultBitOutputStream java.io.OutputStream htsjdk.samtools.cram.io.BitOutputStream
33 htsjdk.samtools.cram.io.ITF8 java.lang.Object
33 htsjdk.samtools.cram.io.InputStreamUtils java.lang.Object
33 htsjdk.samtools.cram.io.LTF8 java.lang.Object
33 htsjdk.samtools.cram.ref.CRAMLazyReferenceSource java.lang.Object htsjdk.samtools.cram.ref.CRAMReferenceSource
1537 htsjdk.samtools.cram.ref.CRAMReferenceSource java.lang.Object
33 htsjdk.samtools.cram.ref.EnaRefService java.lang.Object
33 htsjdk.samtools.cram.ref.GaveUpException java.lang.RuntimeException
33 htsjdk.samtools.cram.ref.ReferenceContext java.lang.Object java.lang.Comparable
16433 htsjdk.samtools.cram.ref.ReferenceContextType java.lang.Enum
33 htsjdk.samtools.cram.ref.ReferenceSource java.lang.Object htsjdk.samtools.cram.ref.CRAMReferenceSource
4128 htsjdk.samtools.cram.structure.AlignmentContext$1 java.lang.Object
33 htsjdk.samtools.cram.structure.AlignmentContext java.lang.Object
33 htsjdk.samtools.cram.structure.AlignmentSpan java.lang.Object
33 htsjdk.samtools.cram.structure.CRAMCodecModelContext java.lang.Object
4128 htsjdk.samtools.cram.structure.CRAMCompressionProfile$1 java.lang.Object
16433 htsjdk.samtools.cram.structure.CRAMCompressionProfile java.lang.Enum
33 htsjdk.samtools.cram.structure.CRAMCompressionRecord java.lang.Object
33 htsjdk.samtools.cram.structure.CRAMEncodingStrategy java.lang.Object
4128 htsjdk.samtools.cram.structure.CRAMRecordReadFeatures$1 java.lang.Object
49 htsjdk.samtools.cram.structure.CRAMRecordReadFeatures$DecodeResult java.lang.Object
33 htsjdk.samtools.cram.structure.CRAMRecordReadFeatures java.lang.Object
33 htsjdk.samtools.cram.structure.CompressionHeader java.lang.Object
32 htsjdk.samtools.cram.structure.CompressionHeaderEncodingMap$1 java.util.LinkedHashSet
4128 htsjdk.samtools.cram.structure.CompressionHeaderEncodingMap$2 java.lang.Object
33 htsjdk.samtools.cram.structure.CompressionHeaderEncodingMap java.lang.Object
4128 htsjdk.samtools.cram.structure.CompressorCache$1 java.lang.Object
48 htsjdk.samtools.cram.structure.CompressorCache$CompressorCacheRecord java.lang.Record
33 htsjdk.samtools.cram.structure.CompressorCache java.lang.Object
49 htsjdk.samtools.cram.structure.CompressorDescriptor java.lang.Record
33 htsjdk.samtools.cram.structure.Container java.lang.Object
33 htsjdk.samtools.cram.structure.ContainerHeader java.lang.Object
49 htsjdk.samtools.cram.structure.CramHeader java.lang.Object
16433 htsjdk.samtools.cram.structure.DataSeries java.lang.Enum
16433 htsjdk.samtools.cram.structure.DataSeriesType java.lang.Enum
33 htsjdk.samtools.cram.structure.EncodingDescriptor java.lang.Object
16433 htsjdk.samtools.cram.structure.EncodingID java.lang.Enum
32 htsjdk.samtools.cram.structure.ReadTag$1 java.lang.ThreadLocal
33 htsjdk.samtools.cram.structure.ReadTag java.lang.Object java.lang.Comparable
4128 htsjdk.samtools.cram.structure.Slice$1 java.lang.Object
33 htsjdk.samtools.cram.structure.Slice java.lang.Object
4128 htsjdk.samtools.cram.structure.SliceBlocks$1 java.lang.Object
33 htsjdk.samtools.cram.structure.SliceBlocks java.lang.Object
33 htsjdk.samtools.cram.structure.SliceBlocksReadStreams java.lang.Object
33 htsjdk.samtools.cram.structure.SliceBlocksWriteStreams java.lang.Object
16432 htsjdk.samtools.cram.structure.SubstitutionBase java.lang.Enum
32 htsjdk.samtools.cram.structure.SubstitutionMatrix$SubstitutionFrequency java.lang.Object
33 htsjdk.samtools.cram.structure.SubstitutionMatrix java.lang.Object
49 htsjdk.samtools.cram.structure.TagKeyCache$TagKeyInfo java.lang.Object
49 htsjdk.samtools.cram.structure.TagKeyCache java.lang.Object
33 htsjdk.samtools.cram.structure.block.Block java.lang.Object
16433 htsjdk.samtools.cram.structure.block.BlockCompressionMethod java.lang.Enum
16433 htsjdk.samtools.cram.structure.block.BlockContentType java.lang.Enum
33 htsjdk.samtools.example.ExampleSamUsage java.lang.Object
49 htsjdk.samtools.example.PrintReadsExample java.lang.Object
33 htsjdk.samtools.fastq.AsyncFastqWriter htsjdk.samtools.util.AbstractAsyncWriter htsjdk.samtools.fastq.FastqWriter
33 htsjdk.samtools.fastq.BasicFastqWriter java.lang.Object htsjdk.samtools.fastq.FastqWriter java.io.Flushable
16433 htsjdk.samtools.fastq.FastqConstants$FastqExtensions java.lang.Enum
33 htsjdk.samtools.fastq.FastqConstants java.lang.Object
49 htsjdk.samtools.fastq.FastqEncoder java.lang.Object
16433 htsjdk.samtools.fastq.FastqReader$LineType java.lang.Enum
33 htsjdk.samtools.fastq.FastqReader java.lang.Object java.util.Iterator java.lang.Iterable java.io.Closeable
33 htsjdk.samtools.fastq.FastqRecord java.lang.Object java.io.Serializable
1537 htsjdk.samtools.fastq.FastqWriter java.lang.Object java.io.Closeable htsjdk.io.Writer
33 htsjdk.samtools.fastq.FastqWriterFactory java.lang.Object
1057 htsjdk.samtools.filter.AbstractJavascriptFilter java.lang.Object
33 htsjdk.samtools.filter.AggregateFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.AlignedFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.DuplicateReadFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.FailsVendorReadQualityFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.FilteringIterator htsjdk.samtools.filter.FilteringSamIterator
33 htsjdk.samtools.filter.FilteringSamIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.samtools.filter.InsertSizeFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.IntervalFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.IntervalKeepPairFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.InvertFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.JavascriptSamRecordFilter htsjdk.samtools.filter.AbstractJavascriptFilter htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.MappingQualityFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.NotPrimaryAlignmentFilter htsjdk.samtools.filter.SecondaryAlignmentFilter
33 htsjdk.samtools.filter.OverclippedReadFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.ReadNameFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
1537 htsjdk.samtools.filter.SamRecordFilter java.lang.Object
33 htsjdk.samtools.filter.SecondaryAlignmentFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.SecondaryOrSupplementaryFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.SolexaNoiseFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.TagFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
33 htsjdk.samtools.filter.WholeReadClippedFilter java.lang.Object htsjdk.samtools.filter.SamRecordFilter
32 htsjdk.samtools.liftover.Chain$ContinuousBlock java.lang.Object
32 htsjdk.samtools.liftover.Chain java.lang.Object
33 htsjdk.samtools.liftover.LiftOver$PartialLiftover java.lang.Object
32 htsjdk.samtools.liftover.LiftOver$TargetIntersection java.lang.Object
33 htsjdk.samtools.liftover.LiftOver java.lang.Object
1537 htsjdk.samtools.metrics.Header java.lang.Object java.io.Serializable
33 htsjdk.samtools.metrics.MetricBase java.lang.Object
33 htsjdk.samtools.metrics.MetricsFile java.lang.Object java.io.Serializable
33 htsjdk.samtools.metrics.StringHeader java.lang.Object htsjdk.samtools.metrics.Header
33 htsjdk.samtools.metrics.VersionHeader java.lang.Object htsjdk.samtools.metrics.Header
1056 htsjdk.samtools.reference.AbstractFastaSequenceFile java.lang.Object htsjdk.samtools.reference.ReferenceSequenceFile
1056 htsjdk.samtools.reference.AbstractIndexedFastaSequenceFile htsjdk.samtools.reference.AbstractFastaSequenceFile
33 htsjdk.samtools.reference.BlockCompressedIndexedFastaSequenceFile htsjdk.samtools.reference.AbstractIndexedFastaSequenceFile
32 htsjdk.samtools.reference.FastaReferenceWriter$NullWriter java.io.Writer
49 htsjdk.samtools.reference.FastaReferenceWriter java.lang.Object java.lang.AutoCloseable
33 htsjdk.samtools.reference.FastaReferenceWriterBuilder java.lang.Object
33 htsjdk.samtools.reference.FastaSequenceFile htsjdk.samtools.reference.AbstractFastaSequenceFile
33 htsjdk.samtools.reference.FastaSequenceIndex java.lang.Object java.lang.Iterable
32 htsjdk.samtools.reference.FastaSequenceIndexCreator$FaiEntryBuilder java.lang.Object
49 htsjdk.samtools.reference.FastaSequenceIndexCreator java.lang.Object
33 htsjdk.samtools.reference.FastaSequenceIndexEntry java.lang.Object
33 htsjdk.samtools.reference.IndexedFastaSequenceFile htsjdk.samtools.reference.AbstractIndexedFastaSequenceFile
33 htsjdk.samtools.reference.ReferenceSequence java.lang.Object htsjdk.beta.plugin.HtsRecord
1537 htsjdk.samtools.reference.ReferenceSequenceFile java.lang.Object java.io.Closeable
33 htsjdk.samtools.reference.ReferenceSequenceFileFactory java.lang.Object
33 htsjdk.samtools.reference.ReferenceSequenceFileWalker java.lang.Object java.io.Closeable
33 htsjdk.samtools.reference.SamLocusAndReferenceIterator$SAMLocusAndReference java.lang.Object
33 htsjdk.samtools.reference.SamLocusAndReferenceIterator htsjdk.samtools.util.IterableOnceIterator
33 htsjdk.samtools.seekablestream.ByteArraySeekableStream htsjdk.samtools.seekablestream.SeekableStream
1537 htsjdk.samtools.seekablestream.ISeekableStreamFactory java.lang.Object
33 htsjdk.samtools.seekablestream.ReadableSeekableStreamByteChannel java.lang.Object java.nio.channels.SeekableByteChannel
32 htsjdk.samtools.seekablestream.SeekableBufferedStream$ExtBufferedInputStream java.io.BufferedInputStream
33 htsjdk.samtools.seekablestream.SeekableBufferedStream htsjdk.samtools.seekablestream.SeekableStream
33 htsjdk.samtools.seekablestream.SeekableFTPStream htsjdk.samtools.seekablestream.SeekableStream
33 htsjdk.samtools.seekablestream.SeekableFTPStreamHelper java.lang.Object
33 htsjdk.samtools.seekablestream.SeekableFileStream htsjdk.samtools.seekablestream.SeekableStream
33 htsjdk.samtools.seekablestream.SeekableHTTPStream htsjdk.samtools.seekablestream.SeekableStream
33 htsjdk.samtools.seekablestream.SeekableMemoryStream htsjdk.samtools.seekablestream.SeekableStream
33 htsjdk.samtools.seekablestream.SeekablePathStream htsjdk.samtools.seekablestream.SeekableStream
1057 htsjdk.samtools.seekablestream.SeekableStream java.io.InputStream
32 htsjdk.samtools.seekablestream.SeekableStreamFactory$DefaultSeekableStreamFactory java.lang.Object htsjdk.samtools.seekablestream.ISeekableStreamFactory
33 htsjdk.samtools.seekablestream.SeekableStreamFactory java.lang.Object
1537 htsjdk.samtools.seekablestream.UserPasswordInput java.lang.Object
32 htsjdk.samtools.util.AbstractAsyncWriter$WriterRunnable java.lang.Object java.lang.Runnable
1057 htsjdk.samtools.util.AbstractAsyncWriter java.lang.Object java.io.Closeable
1057 htsjdk.samtools.util.AbstractIterator java.lang.Object java.util.Iterator
33 htsjdk.samtools.util.AbstractLocusInfo java.lang.Object htsjdk.samtools.util.Locus htsjdk.samtools.util.Locatable
1057 htsjdk.samtools.util.AbstractLocusIterator java.lang.Object java.lang.Iterable htsjdk.samtools.util.CloseableIterator
1057 htsjdk.samtools.util.AbstractProgressLogger java.lang.Object htsjdk.samtools.util.ProgressLoggerInterface
16433 htsjdk.samtools.util.AbstractRecordAndOffset$AlignmentType java.lang.Enum
33 htsjdk.samtools.util.AbstractRecordAndOffset java.lang.Object
33 htsjdk.samtools.util.AsciiWriter java.io.Writer
32 htsjdk.samtools.util.AsyncBlockCompressedInputStream$1 java.lang.Object java.util.concurrent.ThreadFactory
32 htsjdk.samtools.util.AsyncBlockCompressedInputStream$AsyncBlockCompressedInputStreamRunnable java.lang.Object java.lang.Runnable
33 htsjdk.samtools.util.AsyncBlockCompressedInputStream htsjdk.samtools.util.BlockCompressedInputStream
32 htsjdk.samtools.util.AsyncBufferedIterator$1 java.lang.Object java.lang.Runnable
32 htsjdk.samtools.util.AsyncBufferedIterator$IteratorBuffer java.lang.Object java.util.Iterator
33 htsjdk.samtools.util.AsyncBufferedIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.samtools.util.BinaryCodec java.lang.Object java.io.Closeable
33 htsjdk.samtools.util.BlockCompressedFilePointerUtil java.lang.Object
33 htsjdk.samtools.util.BlockCompressedInputStream$DecompressedBlock java.lang.Object
16433 htsjdk.samtools.util.BlockCompressedInputStream$FileTermination java.lang.Enum
33 htsjdk.samtools.util.BlockCompressedInputStream java.io.InputStream htsjdk.samtools.util.LocationAware
33 htsjdk.samtools.util.BlockCompressedOutputStream java.io.OutputStream htsjdk.samtools.util.LocationAware
33 htsjdk.samtools.util.BlockCompressedStreamConstants java.lang.Object
33 htsjdk.samtools.util.BlockGunzipper java.lang.Object
32 htsjdk.samtools.util.BufferedLineReader$StringBackedInputStream java.io.InputStream
33 htsjdk.samtools.util.BufferedLineReader java.io.LineNumberReader htsjdk.samtools.util.LineReader
33 htsjdk.samtools.util.CigarUtil java.lang.Object
1537 htsjdk.samtools.util.CloseableIterator java.lang.Object java.util.Iterator java.io.Closeable
33 htsjdk.samtools.util.CloserUtil java.lang.Object
33 htsjdk.samtools.util.CodeUtil java.lang.Object
1537 htsjdk.samtools.util.CollectionUtil$DefaultingMap$Factory java.lang.Object
33 htsjdk.samtools.util.CollectionUtil$DefaultingMap java.util.HashMap
33 htsjdk.samtools.util.CollectionUtil$MultiMap java.util.HashMap
1057 htsjdk.samtools.util.CollectionUtil$Partitioner java.lang.Object
33 htsjdk.samtools.util.CollectionUtil java.lang.Object
33 htsjdk.samtools.util.ComparableTuple htsjdk.samtools.util.Tuple java.lang.Comparable
33 htsjdk.samtools.util.CoordMath java.lang.Object
33 htsjdk.samtools.util.CoordSpanInputSteam java.io.InputStream
33 htsjdk.samtools.util.CustomGzipOutputStream java.util.zip.GZIPOutputStream
33 htsjdk.samtools.util.DateParser$InvalidDateException htsjdk.samtools.SAMException
33 htsjdk.samtools.util.DateParser java.lang.Object
33 htsjdk.samtools.util.DelegatingIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.samtools.util.DiskBackedQueue java.lang.Object java.util.Queue
33 htsjdk.samtools.util.EdgeReadIterator htsjdk.samtools.util.AbstractLocusIterator
32 htsjdk.samtools.util.EdgingRecordAndOffset$EndEdgingRecordAndOffset htsjdk.samtools.util.EdgingRecordAndOffset
32 htsjdk.samtools.util.EdgingRecordAndOffset$StartEdgingRecordAndOffset htsjdk.samtools.util.EdgingRecordAndOffset
16433 htsjdk.samtools.util.EdgingRecordAndOffset$Type java.lang.Enum
1057 htsjdk.samtools.util.EdgingRecordAndOffset htsjdk.samtools.util.AbstractRecordAndOffset
33 htsjdk.samtools.util.FastLineReader java.lang.Object java.io.Closeable
16433 htsjdk.samtools.util.FastqQualityFormat java.lang.Enum
32 htsjdk.samtools.util.FileAppendStreamLRUCache$Functor java.lang.Object htsjdk.samtools.util.ResourceLimitedMapFunctor
33 htsjdk.samtools.util.FileAppendStreamLRUCache htsjdk.samtools.util.ResourceLimitedMap
49 htsjdk.samtools.util.FileExtensions java.lang.Object
33 htsjdk.samtools.util.FormatUtil java.lang.Object
49 htsjdk.samtools.util.GZIIndex$GZIIndexer java.lang.Object java.io.Closeable
49 htsjdk.samtools.util.GZIIndex$IndexEntry java.lang.Object
49 htsjdk.samtools.util.GZIIndex java.lang.Object
16433 htsjdk.samtools.util.GzipCodec$Format java.lang.Enum
33 htsjdk.samtools.util.GzipCodec java.lang.Object
33 htsjdk.samtools.util.Histogram$Bin java.lang.Object java.io.Serializable
49 htsjdk.samtools.util.Histogram java.lang.Object java.io.Serializable
33 htsjdk.samtools.util.HttpUtils java.lang.Object
32 htsjdk.samtools.util.IOUtil$1 java.lang.Object java.io.FilenameFilter
32 htsjdk.samtools.util.IOUtil$2 htsjdk.samtools.util.IterableOnceIterator
32 htsjdk.samtools.util.IOUtil$3 java.nio.file.SimpleFileVisitor
33 htsjdk.samtools.util.IOUtil java.lang.Object
33 htsjdk.samtools.util.Interval java.lang.Object java.lang.Comparable java.lang.Cloneable htsjdk.tribble.NamedFeature
33 htsjdk.samtools.util.IntervalCodec java.lang.Object htsjdk.samtools.util.SortingCollection$Codec
33 htsjdk.samtools.util.IntervalCoordinateComparator java.lang.Object java.util.Comparator java.io.Serializable
33 htsjdk.samtools.util.IntervalList$IntervalMergerIterator java.lang.Object java.util.Iterator
33 htsjdk.samtools.util.IntervalList java.lang.Object java.lang.Iterable
33 htsjdk.samtools.util.IntervalListReferenceSequenceMask java.lang.Object htsjdk.samtools.util.ReferenceSequenceMask
33 htsjdk.samtools.util.IntervalListWriter java.lang.Object java.io.Closeable
33 htsjdk.samtools.util.IntervalTree$FwdIterator java.lang.Object java.util.Iterator
33 htsjdk.samtools.util.IntervalTree$Node java.lang.Object
33 htsjdk.samtools.util.IntervalTree$OverlapIterator java.lang.Object java.util.Iterator
33 htsjdk.samtools.util.IntervalTree$RevIterator java.lang.Object java.util.Iterator
33 htsjdk.samtools.util.IntervalTree$ValuesIterator java.lang.Object java.util.Iterator
33 htsjdk.samtools.util.IntervalTree java.lang.Object java.lang.Iterable
32 htsjdk.samtools.util.IntervalTreeMap$EntryIterator java.lang.Object java.util.Iterator
32 htsjdk.samtools.util.IntervalTreeMap$EntrySet java.util.AbstractSet
32 htsjdk.samtools.util.IntervalTreeMap$MapEntry java.lang.Object java.util.Map$Entry
33 htsjdk.samtools.util.IntervalTreeMap java.util.AbstractMap
33 htsjdk.samtools.util.IntervalUtil$IntervalCombiner java.lang.Object
33 htsjdk.samtools.util.IntervalUtil java.lang.Object
32 htsjdk.samtools.util.Iso8601Date$1 java.lang.ThreadLocal
33 htsjdk.samtools.util.Iso8601Date java.util.Date
33 htsjdk.samtools.util.IterableAdapter java.lang.Object java.lang.Iterable
1057 htsjdk.samtools.util.IterableOnceIterator java.lang.Object java.lang.Iterable java.util.Iterator java.io.Closeable
33 htsjdk.samtools.util.Iterables java.lang.Object
1537 htsjdk.samtools.util.Lazy$LazyInitializer java.lang.Object java.util.function.Supplier
33 htsjdk.samtools.util.Lazy java.lang.Object
1537 htsjdk.samtools.util.LineReader java.lang.Object java.io.Closeable
33 htsjdk.samtools.util.ListMap java.util.HashMap
1537 htsjdk.samtools.util.Locatable java.lang.Object
1537 htsjdk.samtools.util.LocationAware java.lang.Object
1537 htsjdk.samtools.util.Locus java.lang.Object
33 htsjdk.samtools.util.LocusComparator java.lang.Object java.util.Comparator java.io.Serializable
33 htsjdk.samtools.util.LocusImpl java.lang.Object htsjdk.samtools.util.Locus
16433 htsjdk.samtools.util.Log$LogLevel java.lang.Enum
49 htsjdk.samtools.util.Log java.lang.Object
33 htsjdk.samtools.util.Md5CalculatingInputStream java.io.InputStream
33 htsjdk.samtools.util.Md5CalculatingOutputStream java.io.OutputStream
32 htsjdk.samtools.util.MergingIterator$ComparableIterator htsjdk.samtools.util.PeekableIterator java.lang.Comparable
33 htsjdk.samtools.util.MergingIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
49 htsjdk.samtools.util.Murmur3 java.lang.Object java.io.Serializable
33 htsjdk.samtools.util.OverlapDetector java.lang.Object
33 htsjdk.samtools.util.PeekIterator java.lang.Object java.util.Iterator
33 htsjdk.samtools.util.PeekableIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
49 htsjdk.samtools.util.PositionalOutputStream java.io.OutputStream htsjdk.samtools.util.LocationAware
32 htsjdk.samtools.util.ProcessExecutor$1 java.lang.Object java.util.concurrent.ThreadFactory
33 htsjdk.samtools.util.ProcessExecutor$ExitStatusAndOutput java.lang.Object
32 htsjdk.samtools.util.ProcessExecutor$LogErrorProcessOutputReader htsjdk.samtools.util.ProcessExecutor$ProcessOutputReader
32 htsjdk.samtools.util.ProcessExecutor$LogInfoProcessOutputReader htsjdk.samtools.util.ProcessExecutor$ProcessOutputReader
1056 htsjdk.samtools.util.ProcessExecutor$ProcessOutputReader java.lang.Object java.lang.Runnable
32 htsjdk.samtools.util.ProcessExecutor$StringBuilderProcessOutputReader htsjdk.samtools.util.ProcessExecutor$ProcessOutputReader
33 htsjdk.samtools.util.ProcessExecutor java.lang.Object
33 htsjdk.samtools.util.ProgressLogger htsjdk.samtools.util.AbstractProgressLogger
1537 htsjdk.samtools.util.ProgressLoggerInterface java.lang.Object
32 htsjdk.samtools.util.QualityEncodingDetector$1 java.lang.Object java.util.Iterator
4128 htsjdk.samtools.util.QualityEncodingDetector$2 java.lang.Object
16433 htsjdk.samtools.util.QualityEncodingDetector$FileContext java.lang.Enum
32 htsjdk.samtools.util.QualityEncodingDetector$QualityRecordAggregator java.lang.Object
16432 htsjdk.samtools.util.QualityEncodingDetector$QualityScheme java.lang.Enum
32 htsjdk.samtools.util.QualityEncodingDetector$Range java.lang.Object
33 htsjdk.samtools.util.QualityEncodingDetector java.lang.Object
49 htsjdk.samtools.util.QualityUtil java.lang.Object
1537 htsjdk.samtools.util.ReferenceSequenceMask java.lang.Object
33 htsjdk.samtools.util.RelativeIso8601Date htsjdk.samtools.util.Iso8601Date
32 htsjdk.samtools.util.ResourceLimitedMap$1 java.util.LinkedHashMap
33 htsjdk.samtools.util.ResourceLimitedMap java.lang.Object
1537 htsjdk.samtools.util.ResourceLimitedMapFunctor java.lang.Object
33 htsjdk.samtools.util.RuntimeEOFException htsjdk.samtools.SAMException
33 htsjdk.samtools.util.RuntimeIOException htsjdk.samtools.SAMException
33 htsjdk.samtools.util.RuntimeScriptException java.lang.RuntimeException
32 htsjdk.samtools.util.SAMRecordPrefetchingIterator$Either java.lang.Object
33 htsjdk.samtools.util.SAMRecordPrefetchingIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
49 htsjdk.samtools.util.SamConstants java.lang.Object
49 htsjdk.samtools.util.SamLocusIterator$LocusInfo htsjdk.samtools.util.AbstractLocusInfo
33 htsjdk.samtools.util.SamLocusIterator$RecordAndOffset htsjdk.samtools.util.AbstractRecordAndOffset
33 htsjdk.samtools.util.SamLocusIterator htsjdk.samtools.util.AbstractLocusIterator
32 htsjdk.samtools.util.SamRecordIntervalIteratorFactory$StopAfterFilteringIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
33 htsjdk.samtools.util.SamRecordIntervalIteratorFactory java.lang.Object
32 htsjdk.samtools.util.SamRecordTrackingBuffer$BufferBlock java.lang.Object
33 htsjdk.samtools.util.SamRecordTrackingBuffer java.lang.Object
1057 htsjdk.samtools.util.SamRecordWithOrdinal java.lang.Object
33 htsjdk.samtools.util.SequenceUtil$SequenceListsDifferException htsjdk.samtools.SAMException
33 htsjdk.samtools.util.SequenceUtil java.lang.Object
1536 htsjdk.samtools.util.SnappyLoader$IOFunction java.lang.Object
33 htsjdk.samtools.util.SnappyLoader java.lang.Object
32 htsjdk.samtools.util.SnappyLoaderInternal java.lang.Object
33 htsjdk.samtools.util.SolexaQualityConverter java.lang.Object
1537 htsjdk.samtools.util.SortingCollection$Codec java.lang.Object java.lang.Cloneable
32 htsjdk.samtools.util.SortingCollection$FileRecordIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
32 htsjdk.samtools.util.SortingCollection$InMemoryIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
32 htsjdk.samtools.util.SortingCollection$MergingIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
32 htsjdk.samtools.util.SortingCollection$PeekFileRecordIterator htsjdk.samtools.util.PeekIterator
32 htsjdk.samtools.util.SortingCollection$PeekFileRecordIteratorComparator java.lang.Object java.util.Comparator
33 htsjdk.samtools.util.SortingCollection java.lang.Object java.lang.Iterable
32 htsjdk.samtools.util.SortingLongCollection$FileValueIterator java.lang.Object
32 htsjdk.samtools.util.SortingLongCollection$PeekFileValueIterator java.lang.Object
32 htsjdk.samtools.util.SortingLongCollection$PeekFileValueIteratorComparator java.lang.Object java.util.Comparator java.io.Serializable
33 htsjdk.samtools.util.SortingLongCollection java.lang.Object
33 htsjdk.samtools.util.StopWatch java.lang.Object
33 htsjdk.samtools.util.StringLineReader htsjdk.samtools.util.BufferedLineReader
33 htsjdk.samtools.util.StringUtil java.lang.Object
33 htsjdk.samtools.util.TempStreamFactory java.lang.Object
33 htsjdk.samtools.util.TerminatorlessBlockCompressedOutputStream htsjdk.samtools.util.BlockCompressedOutputStream
33 htsjdk.samtools.util.TestUtil java.lang.Object
33 htsjdk.samtools.util.TrimmingUtil java.lang.Object
33 htsjdk.samtools.util.Tuple java.lang.Object
33 htsjdk.samtools.util.WholeGenomeReferenceSequenceMask java.lang.Object htsjdk.samtools.util.ReferenceSequenceMask
32 htsjdk.samtools.util.ftp.FTPClient$SocketInputStream java.io.FilterInputStream
33 htsjdk.samtools.util.ftp.FTPClient java.lang.Object
33 htsjdk.samtools.util.ftp.FTPReply java.lang.Object
33 htsjdk.samtools.util.ftp.FTPStream java.io.FilterInputStream
33 htsjdk.samtools.util.ftp.FTPUtils java.lang.Object
16433 htsjdk.samtools.util.htsget.HtsgetClass java.lang.Enum
33 htsjdk.samtools.util.htsget.HtsgetErrorResponse java.lang.Object
16433 htsjdk.samtools.util.htsget.HtsgetFormat java.lang.Enum
33 htsjdk.samtools.util.htsget.HtsgetMalformedResponseException java.lang.RuntimeException
33 htsjdk.samtools.util.htsget.HtsgetPOSTRequest htsjdk.samtools.util.htsget.HtsgetRequest
33 htsjdk.samtools.util.htsget.HtsgetRequest java.lang.Object
16433 htsjdk.samtools.util.htsget.HtsgetRequestField java.lang.Enum
32 htsjdk.samtools.util.htsget.HtsgetResponse$1 java.lang.Object java.util.Enumeration
33 htsjdk.samtools.util.htsget.HtsgetResponse$Block java.lang.Object
33 htsjdk.samtools.util.htsget.HtsgetResponse java.lang.Object
33 htsjdk.samtools.util.nio.DeleteOnExitPathHook java.lang.Object
33 htsjdk.samtools.util.zip.DeflaterFactory java.lang.Object
33 htsjdk.samtools.util.zip.InflaterFactory java.lang.Object
32 htsjdk.samtools.util.zip.LibdeflateDeflater java.util.zip.Deflater
32 htsjdk.samtools.util.zip.LibdeflateInflater java.util.zip.Inflater
1057 htsjdk.tribble.AbstractFeatureCodec java.lang.Object htsjdk.tribble.FeatureCodec
33 htsjdk.tribble.AbstractFeatureReader$ComponentMethods java.lang.Object
32 htsjdk.tribble.AbstractFeatureReader$EmptyIterator java.lang.Object htsjdk.tribble.CloseableTribbleIterator
1057 htsjdk.tribble.AbstractFeatureReader java.lang.Object htsjdk.tribble.FeatureReader
1057 htsjdk.tribble.AsciiFeatureCodec htsjdk.tribble.AbstractFeatureCodec
1057 htsjdk.tribble.BinaryFeatureCodec java.lang.Object htsjdk.tribble.FeatureCodec
1537 htsjdk.tribble.CloseableTribbleIterator java.lang.Object htsjdk.samtools.util.CloseableIterator java.lang.Iterable
1537 htsjdk.tribble.Feature java.lang.Object htsjdk.samtools.util.Locatable
1537 htsjdk.tribble.FeatureCodec java.lang.Object
33 htsjdk.tribble.FeatureCodecHeader java.lang.Object
1537 htsjdk.tribble.FeatureReader java.lang.Object java.io.Closeable
32 htsjdk.tribble.IntervalList.IntervalListCodec$1 java.lang.Object htsjdk.samtools.util.LineReader
33 htsjdk.tribble.IntervalList.IntervalListCodec htsjdk.tribble.AsciiFeatureCodec
33 htsjdk.tribble.MutableFeature java.lang.Object htsjdk.tribble.Feature
1537 htsjdk.tribble.NameAwareCodec java.lang.Object
1537 htsjdk.tribble.NamedFeature java.lang.Object htsjdk.tribble.Feature
33 htsjdk.tribble.SimpleFeature java.lang.Object htsjdk.tribble.Feature
32 htsjdk.tribble.TabixFeatureReader$FeatureIterator java.lang.Object htsjdk.tribble.CloseableTribbleIterator
33 htsjdk.tribble.TabixFeatureReader htsjdk.tribble.AbstractFeatureReader
33 htsjdk.tribble.Tribble java.lang.Object
33 htsjdk.tribble.TribbleException$CorruptedIndexFile htsjdk.tribble.TribbleException
33 htsjdk.tribble.TribbleException$FeatureFileDoesntExist htsjdk.tribble.TribbleException
33 htsjdk.tribble.TribbleException$InternalCodecException htsjdk.tribble.TribbleException
33 htsjdk.tribble.TribbleException$InvalidDecodeLine htsjdk.tribble.TribbleException
33 htsjdk.tribble.TribbleException$InvalidHeader htsjdk.tribble.TribbleException
33 htsjdk.tribble.TribbleException$MalformedFeatureFile htsjdk.tribble.TribbleException
33 htsjdk.tribble.TribbleException$TabixReaderFailure htsjdk.tribble.TribbleException
33 htsjdk.tribble.TribbleException$UnableToCreateCorrectIndexType htsjdk.tribble.TribbleException
33 htsjdk.tribble.TribbleException$UnableToReadIndexFile htsjdk.tribble.TribbleException
33 htsjdk.tribble.TribbleException java.lang.RuntimeException
32 htsjdk.tribble.TribbleIndexedFeatureReader$BlockStreamWrapper java.io.InputStream
32 htsjdk.tribble.TribbleIndexedFeatureReader$QueryIterator java.lang.Object htsjdk.tribble.CloseableTribbleIterator
32 htsjdk.tribble.TribbleIndexedFeatureReader$WFIterator java.lang.Object htsjdk.tribble.CloseableTribbleIterator
33 htsjdk.tribble.TribbleIndexedFeatureReader htsjdk.tribble.AbstractFeatureReader
16433 htsjdk.tribble.annotation.Strand java.lang.Enum
16433 htsjdk.tribble.bed.BEDCodec$StartOffset java.lang.Enum
33 htsjdk.tribble.bed.BEDCodec htsjdk.tribble.AsciiFeatureCodec
1537 htsjdk.tribble.bed.BEDFeature java.lang.Object htsjdk.tribble.NamedFeature
33 htsjdk.tribble.bed.FullBEDFeature$Exon java.lang.Object
33 htsjdk.tribble.bed.FullBEDFeature$Exon2 java.lang.Object
33 htsjdk.tribble.bed.FullBEDFeature htsjdk.tribble.bed.SimpleBEDFeature htsjdk.tribble.bed.BEDFeature
33 htsjdk.tribble.bed.SimpleBEDFeature java.lang.Object htsjdk.tribble.bed.BEDFeature
33 htsjdk.tribble.example.CountRecords java.lang.Object
33 htsjdk.tribble.example.ExampleBinaryCodec htsjdk.tribble.BinaryFeatureCodec
33 htsjdk.tribble.example.IndexToTable java.lang.Object
33 htsjdk.tribble.example.IndicesAreEqual java.lang.Object
33 htsjdk.tribble.example.ProfileIndexReading java.lang.Object
33 htsjdk.tribble.exception.CodecLineParsingException java.lang.RuntimeException
33 htsjdk.tribble.exception.UnsortedFileException java.lang.RuntimeException
33 htsjdk.tribble.gff.Gff3BaseData java.lang.Object htsjdk.samtools.util.Locatable
4128 htsjdk.tribble.gff.Gff3Codec$1 java.lang.Object
16433 htsjdk.tribble.gff.Gff3Codec$DecodeDepth java.lang.Enum
16432 htsjdk.tribble.gff.Gff3Codec$Gff3Directive$1 htsjdk.tribble.gff.Gff3Codec$Gff3Directive
16432 htsjdk.tribble.gff.Gff3Codec$Gff3Directive$2 htsjdk.tribble.gff.Gff3Codec$Gff3Directive
16432 htsjdk.tribble.gff.Gff3Codec$Gff3Directive$3 htsjdk.tribble.gff.Gff3Codec$Gff3Directive
16432 htsjdk.tribble.gff.Gff3Codec$Gff3Directive$4 htsjdk.tribble.gff.Gff3Codec$Gff3Directive
17441 htsjdk.tribble.gff.Gff3Codec$Gff3Directive java.lang.Enum
33 htsjdk.tribble.gff.Gff3Codec htsjdk.tribble.AbstractFeatureCodec
33 htsjdk.tribble.gff.Gff3Constants java.lang.Object
1537 htsjdk.tribble.gff.Gff3Feature java.lang.Object htsjdk.tribble.Feature
32 htsjdk.tribble.gff.Gff3FeatureImpl$Gff3Graph java.lang.Object
33 htsjdk.tribble.gff.Gff3FeatureImpl java.lang.Object htsjdk.tribble.gff.Gff3Feature
33 htsjdk.tribble.gff.Gff3Writer java.lang.Object java.io.Closeable
33 htsjdk.tribble.gff.SequenceRegion java.lang.Object htsjdk.samtools.util.Locatable
33 htsjdk.tribble.index.AbstractIndex$BlockStats java.lang.Object
16433 htsjdk.tribble.index.AbstractIndex$IndexType java.lang.Enum
1057 htsjdk.tribble.index.AbstractIndex java.lang.Object htsjdk.tribble.index.MutableIndex
33 htsjdk.tribble.index.Block java.lang.Object
1537 htsjdk.tribble.index.ChrIndex java.lang.Object
33 htsjdk.tribble.index.DynamicIndexCreator htsjdk.tribble.index.TribbleIndexCreator
1537 htsjdk.tribble.index.Index java.lang.Object
1537 htsjdk.tribble.index.IndexCreator java.lang.Object
4128 htsjdk.tribble.index.IndexFactory$1 java.lang.Object
32 htsjdk.tribble.index.IndexFactory$FeatureIterator java.lang.Object htsjdk.tribble.CloseableTribbleIterator
16433 htsjdk.tribble.index.IndexFactory$IndexBalanceApproach java.lang.Enum
1536 htsjdk.tribble.index.IndexFactory$IndexType$IndexFromStreamFunction java.lang.Object
16433 htsjdk.tribble.index.IndexFactory$IndexType java.lang.Enum
33 htsjdk.tribble.index.IndexFactory java.lang.Object
1537 htsjdk.tribble.index.MutableIndex java.lang.Object htsjdk.tribble.index.Index
1057 htsjdk.tribble.index.TribbleIndexCreator java.lang.Object htsjdk.tribble.index.IndexCreator
33 htsjdk.tribble.index.interval.Interval java.lang.Object java.lang.Comparable
33 htsjdk.tribble.index.interval.IntervalIndexCreator htsjdk.tribble.index.TribbleIndexCreator
32 htsjdk.tribble.index.interval.IntervalTree$Node java.lang.Object
33 htsjdk.tribble.index.interval.IntervalTree java.lang.Object
32 htsjdk.tribble.index.interval.IntervalTreeIndex$ChrIndex$1 java.lang.Object java.util.Comparator
33 htsjdk.tribble.index.interval.IntervalTreeIndex$ChrIndex java.lang.Object htsjdk.tribble.index.ChrIndex
33 htsjdk.tribble.index.interval.IntervalTreeIndex htsjdk.tribble.index.AbstractIndex
32 htsjdk.tribble.index.interval.MutableInterval java.lang.Object
33 htsjdk.tribble.index.linear.LinearIndex$ChrIndex java.lang.Object htsjdk.tribble.index.ChrIndex
33 htsjdk.tribble.index.linear.LinearIndex htsjdk.tribble.index.AbstractIndex
33 htsjdk.tribble.index.linear.LinearIndexCreator htsjdk.tribble.index.TribbleIndexCreator
32 htsjdk.tribble.index.tabix.AllRefsTabixIndexCreator$TabixFeature java.lang.Object htsjdk.samtools.BinningIndexBuilder$FeatureToBeIndexed java.lang.Comparable
33 htsjdk.tribble.index.tabix.AllRefsTabixIndexCreator java.lang.Object htsjdk.tribble.index.IndexCreator
32 htsjdk.tribble.index.tabix.StreamBasedTabixIndexCreator$StreamBasedTabixIndex htsjdk.tribble.index.tabix.TabixIndex
33 htsjdk.tribble.index.tabix.StreamBasedTabixIndexCreator htsjdk.tribble.index.tabix.AllRefsTabixIndexCreator
33 htsjdk.tribble.index.tabix.TabixFormat java.lang.Object java.lang.Cloneable
33 htsjdk.tribble.index.tabix.TabixIndex java.lang.Object htsjdk.tribble.index.Index
32 htsjdk.tribble.index.tabix.TabixIndexCreator$TabixFeature java.lang.Object htsjdk.samtools.BinningIndexBuilder$FeatureToBeIndexed java.lang.Comparable
33 htsjdk.tribble.index.tabix.TabixIndexCreator java.lang.Object htsjdk.tribble.index.IndexCreator
33 htsjdk.tribble.index.tabix.TabixIndexMerger htsjdk.samtools.IndexMerger
33 htsjdk.tribble.readers.AsciiLineReader java.lang.Object htsjdk.tribble.readers.LineReader htsjdk.samtools.util.LocationAware
32 htsjdk.tribble.readers.AsciiLineReaderIterator$TupleIterator htsjdk.samtools.util.AbstractIterator htsjdk.samtools.util.LocationAware
33 htsjdk.tribble.readers.AsciiLineReaderIterator java.lang.Object htsjdk.samtools.util.LocationAware htsjdk.tribble.readers.LineIterator java.io.Closeable
32 htsjdk.tribble.readers.BlockCompressedAsciiLineReader htsjdk.tribble.readers.AsciiLineReader
1537 htsjdk.tribble.readers.LineIterator java.lang.Object java.util.Iterator
33 htsjdk.tribble.readers.LineIteratorImpl htsjdk.samtools.util.AbstractIterator htsjdk.tribble.readers.LineIterator java.io.Closeable
1537 htsjdk.tribble.readers.LineReader java.lang.Object java.io.Closeable
33 htsjdk.tribble.readers.LongLineBufferedReader java.io.Reader
1537 htsjdk.tribble.readers.Positional java.lang.Object htsjdk.samtools.util.LocationAware
49 htsjdk.tribble.readers.PositionalBufferedStream java.io.InputStream htsjdk.tribble.readers.Positional
49 htsjdk.tribble.readers.SynchronousLineReader java.lang.Object htsjdk.tribble.readers.LineReader
33 htsjdk.tribble.readers.TabixIteratorLineReader java.lang.Object htsjdk.tribble.readers.LineReader
32 htsjdk.tribble.readers.TabixReader$1 java.lang.Object htsjdk.tribble.readers.TabixReader$Iterator
1537 htsjdk.tribble.readers.TabixReader$Iterator java.lang.Object
32 htsjdk.tribble.readers.TabixReader$IteratorImpl java.lang.Object htsjdk.tribble.readers.TabixReader$Iterator
33 htsjdk.tribble.readers.TabixReader$TIndex java.lang.Object
32 htsjdk.tribble.readers.TabixReader$TIntv java.lang.Object
33 htsjdk.tribble.readers.TabixReader$TPair64 java.lang.Object java.lang.Comparable
33 htsjdk.tribble.readers.TabixReader java.lang.Object java.lang.AutoCloseable
33 htsjdk.tribble.util.FTPHelper java.lang.Object htsjdk.tribble.util.URLHelper
32 htsjdk.tribble.util.HTTPHelper$WrapperInputStream java.io.FilterInputStream
33 htsjdk.tribble.util.HTTPHelper java.lang.Object htsjdk.tribble.util.URLHelper
33 htsjdk.tribble.util.LittleEndianInputStream java.io.FilterInputStream
49 htsjdk.tribble.util.LittleEndianOutputStream java.io.FilterOutputStream
33 htsjdk.tribble.util.MathUtils$RunningStat java.lang.Object
33 htsjdk.tribble.util.MathUtils java.lang.Object
33 htsjdk.tribble.util.ParsingUtils java.lang.Object
33 htsjdk.tribble.util.RemoteURLHelper java.lang.Object htsjdk.tribble.util.URLHelper
33 htsjdk.tribble.util.TabixUtils$TIndex java.lang.Object
33 htsjdk.tribble.util.TabixUtils$TIntv java.lang.Object
33 htsjdk.tribble.util.TabixUtils$TPair64 java.lang.Object java.lang.Comparable
33 htsjdk.tribble.util.TabixUtils java.lang.Object
1537 htsjdk.tribble.util.URLHelper java.lang.Object
1537 htsjdk.tribble.util.URLHelperFactory java.lang.Object
49 htsjdk.tribble.util.popgen.HardyWeinbergCalculation java.lang.Object
33 htsjdk.utils.ClassFinder java.lang.Object
33 htsjdk.utils.ValidationUtils java.lang.Object
33 htsjdk.variant.bcf2.BCF2Codec$LazyData java.lang.Object
49 htsjdk.variant.bcf2.BCF2Codec$SitesInfoForDecoding java.lang.Object
33 htsjdk.variant.bcf2.BCF2Codec htsjdk.tribble.BinaryFeatureCodec
4128 htsjdk.variant.bcf2.BCF2Decoder$1 java.lang.Object
49 htsjdk.variant.bcf2.BCF2Decoder java.lang.Object
32 htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$ADDecoder java.lang.Object htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$Decoder
32 htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$DPDecoder java.lang.Object htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$Decoder
1537 htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$Decoder java.lang.Object
32 htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$FTDecoder java.lang.Object htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$Decoder
32 htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$GQDecoder java.lang.Object htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$Decoder
32 htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$GTDecoder java.lang.Object htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$Decoder
32 htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$GenericDecoder java.lang.Object htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$Decoder
32 htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$PLDecoder java.lang.Object htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders$Decoder
33 htsjdk.variant.bcf2.BCF2GenotypeFieldDecoders java.lang.Object
33 htsjdk.variant.bcf2.BCF2LazyGenotypesDecoder java.lang.Object htsjdk.variant.variantcontext.LazyGenotypesContext$LazyParser
16432 htsjdk.variant.bcf2.BCF2Type$1 htsjdk.variant.bcf2.BCF2Type
16432 htsjdk.variant.bcf2.BCF2Type$2 htsjdk.variant.bcf2.BCF2Type
16432 htsjdk.variant.bcf2.BCF2Type$3 htsjdk.variant.bcf2.BCF2Type
16432 htsjdk.variant.bcf2.BCF2Type$4 htsjdk.variant.bcf2.BCF2Type
16432 htsjdk.variant.bcf2.BCF2Type$5 htsjdk.variant.bcf2.BCF2Type
16432 htsjdk.variant.bcf2.BCF2Type$6 htsjdk.variant.bcf2.BCF2Type
16417 htsjdk.variant.bcf2.BCF2Type java.lang.Enum
4128 htsjdk.variant.bcf2.BCF2Utils$1 java.lang.Object
49 htsjdk.variant.bcf2.BCF2Utils java.lang.Object
49 htsjdk.variant.bcf2.BCFVersion java.lang.Object
49 htsjdk.variant.example.PrintVariantsExample java.lang.Object
33 htsjdk.variant.utils.BinomialCoefficientUtil java.lang.Object
33 htsjdk.variant.utils.GeneralUtils java.lang.Object
16432 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE$1 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE
16432 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE$2 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE
16432 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE$3 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE
16432 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE$4 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE
16432 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE$5 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE
16432 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE$6 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE
17440 htsjdk.variant.utils.SAMSequenceDictionaryExtractor$TYPE java.lang.Enum
33 htsjdk.variant.utils.SAMSequenceDictionaryExtractor java.lang.Object
49 htsjdk.variant.utils.VCFHeaderReader java.lang.Object
1537 htsjdk.variant.variantcontext.Allele java.lang.Object java.lang.Comparable java.io.Serializable
49 htsjdk.variant.variantcontext.CommonInfo java.lang.Object java.io.Serializable
49 htsjdk.variant.variantcontext.FastGenotype htsjdk.variant.variantcontext.Genotype
1057 htsjdk.variant.variantcontext.Genotype java.lang.Object java.lang.Comparable java.io.Serializable
49 htsjdk.variant.variantcontext.GenotypeBuilder java.lang.Object
1536 htsjdk.variant.variantcontext.GenotypeJEXLContext$AttributeGetter java.lang.Object
33 htsjdk.variant.variantcontext.GenotypeJEXLContext htsjdk.variant.variantcontext.VariantJEXLContext
33 htsjdk.variant.variantcontext.GenotypeLikelihoods$GenotypeLikelihoodsAllelePair java.lang.Object
32 htsjdk.variant.variantcontext.GenotypeLikelihoods$PLIndexAllelesList java.lang.Object
49 htsjdk.variant.variantcontext.GenotypeLikelihoods java.lang.Object
32 htsjdk.variant.variantcontext.GenotypeNumLikelihoodsCache$CacheKey java.lang.Object
32 htsjdk.variant.variantcontext.GenotypeNumLikelihoodsCache java.lang.Object
16433 htsjdk.variant.variantcontext.GenotypeType java.lang.Enum
32 htsjdk.variant.variantcontext.GenotypesContext$1 java.lang.Object java.lang.Iterable
48 htsjdk.variant.variantcontext.GenotypesContext$InOrderIterator java.lang.Object java.util.Iterator
33 htsjdk.variant.variantcontext.GenotypesContext java.lang.Object java.util.List java.io.Serializable
32 htsjdk.variant.variantcontext.JEXLMap java.lang.Object java.util.Map
16433 htsjdk.variant.variantcontext.JexlMissingValueTreatment java.lang.Enum
33 htsjdk.variant.variantcontext.LazyGenotypesContext$LazyData java.lang.Object
1537 htsjdk.variant.variantcontext.LazyGenotypesContext$LazyParser java.lang.Object
33 htsjdk.variant.variantcontext.LazyGenotypesContext htsjdk.variant.variantcontext.GenotypesContext
33 htsjdk.variant.variantcontext.SimpleAllele java.lang.Object htsjdk.variant.variantcontext.Allele
16433 htsjdk.variant.variantcontext.StructuralVariantType java.lang.Enum
4128 htsjdk.variant.variantcontext.VariantContext$1 java.lang.Object
16433 htsjdk.variant.variantcontext.VariantContext$Type java.lang.Enum
16432 htsjdk.variant.variantcontext.VariantContext$Validation$1 htsjdk.variant.variantcontext.VariantContext$Validation
16432 htsjdk.variant.variantcontext.VariantContext$Validation$2 htsjdk.variant.variantcontext.VariantContext$Validation
16432 htsjdk.variant.variantcontext.VariantContext$Validation$3 htsjdk.variant.variantcontext.VariantContext$Validation
17441 htsjdk.variant.variantcontext.VariantContext$Validation java.lang.Enum
33 htsjdk.variant.variantcontext.VariantContext java.lang.Object htsjdk.beta.plugin.HtsRecord htsjdk.tribble.Feature java.io.Serializable
33 htsjdk.variant.variantcontext.VariantContextBuilder java.lang.Object
33 htsjdk.variant.variantcontext.VariantContextComparator java.lang.Object java.util.Comparator java.io.Serializable
33 htsjdk.variant.variantcontext.VariantContextUtils$JexlVCMatchExp java.lang.Object
33 htsjdk.variant.variantcontext.VariantContextUtils java.lang.Object
1536 htsjdk.variant.variantcontext.VariantJEXLContext$AttributeGetter java.lang.Object
32 htsjdk.variant.variantcontext.VariantJEXLContext java.lang.Object org.apache.commons.jexl2.JexlContext
33 htsjdk.variant.variantcontext.filter.CompoundFilter java.util.ArrayList htsjdk.variant.variantcontext.filter.VariantContextFilter
33 htsjdk.variant.variantcontext.filter.FilteringIterator htsjdk.variant.variantcontext.filter.FilteringVariantContextIterator
33 htsjdk.variant.variantcontext.filter.FilteringVariantContextIterator java.lang.Object htsjdk.samtools.util.CloseableIterator java.lang.Iterable
33 htsjdk.variant.variantcontext.filter.GenotypeQualityFilter java.lang.Object htsjdk.variant.variantcontext.filter.VariantContextFilter
33 htsjdk.variant.variantcontext.filter.HeterozygosityFilter java.lang.Object htsjdk.variant.variantcontext.filter.VariantContextFilter
33 htsjdk.variant.variantcontext.filter.JavascriptVariantFilter htsjdk.samtools.filter.AbstractJavascriptFilter htsjdk.variant.variantcontext.filter.VariantContextFilter
33 htsjdk.variant.variantcontext.filter.PassingVariantFilter java.lang.Object htsjdk.variant.variantcontext.filter.VariantContextFilter
33 htsjdk.variant.variantcontext.filter.SnpFilter java.lang.Object htsjdk.variant.variantcontext.filter.VariantContextFilter
1537 htsjdk.variant.variantcontext.filter.VariantContextFilter java.lang.Object java.util.function.Predicate
33 htsjdk.variant.variantcontext.writer.AsyncVariantContextWriter htsjdk.samtools.util.AbstractAsyncWriter htsjdk.variant.variantcontext.writer.VariantContextWriter
4128 htsjdk.variant.variantcontext.writer.BCF2Encoder$1 java.lang.Object
49 htsjdk.variant.variantcontext.writer.BCF2Encoder java.lang.Object
33 htsjdk.variant.variantcontext.writer.BCF2FieldEncoder$AtomicInt htsjdk.variant.variantcontext.writer.BCF2FieldEncoder
33 htsjdk.variant.variantcontext.writer.BCF2FieldEncoder$Flag htsjdk.variant.variantcontext.writer.BCF2FieldEncoder
33 htsjdk.variant.variantcontext.writer.BCF2FieldEncoder$Float htsjdk.variant.variantcontext.writer.BCF2FieldEncoder
33 htsjdk.variant.variantcontext.writer.BCF2FieldEncoder$GenericInts htsjdk.variant.variantcontext.writer.BCF2FieldEncoder
33 htsjdk.variant.variantcontext.writer.BCF2FieldEncoder$IntArray htsjdk.variant.variantcontext.writer.BCF2FieldEncoder
33 htsjdk.variant.variantcontext.writer.BCF2FieldEncoder$StringOrCharacter htsjdk.variant.variantcontext.writer.BCF2FieldEncoder
1057 htsjdk.variant.variantcontext.writer.BCF2FieldEncoder java.lang.Object
33 htsjdk.variant.variantcontext.writer.BCF2FieldWriter$FTGenotypesWriter htsjdk.variant.variantcontext.writer.BCF2FieldWriter$StaticallyTypeGenotypesWriter
33 htsjdk.variant.variantcontext.writer.BCF2FieldWriter$GTWriter htsjdk.variant.variantcontext.writer.BCF2FieldWriter$GenotypesWriter
33 htsjdk.variant.variantcontext.writer.BCF2FieldWriter$GenericSiteWriter htsjdk.variant.variantcontext.writer.BCF2FieldWriter$SiteWriter
1057 htsjdk.variant.variantcontext.writer.BCF2FieldWriter$GenotypesWriter htsjdk.variant.variantcontext.writer.BCF2FieldWriter
33 htsjdk.variant.variantcontext.writer.BCF2FieldWriter$IGFGenotypesWriter htsjdk.variant.variantcontext.writer.BCF2FieldWriter$GenotypesWriter
33 htsjdk.variant.variantcontext.writer.BCF2FieldWriter$IntegerTypeGenotypesWriter htsjdk.variant.variantcontext.writer.BCF2FieldWriter$GenotypesWriter
1057 htsjdk.variant.variantcontext.writer.BCF2FieldWriter$SiteWriter htsjdk.variant.variantcontext.writer.BCF2FieldWriter
33 htsjdk.variant.variantcontext.writer.BCF2FieldWriter$StaticallyTypeGenotypesWriter htsjdk.variant.variantcontext.writer.BCF2FieldWriter$GenotypesWriter
1057 htsjdk.variant.variantcontext.writer.BCF2FieldWriter java.lang.Object
4128 htsjdk.variant.variantcontext.writer.BCF2FieldWriterManager$1 java.lang.Object
33 htsjdk.variant.variantcontext.writer.BCF2FieldWriterManager java.lang.Object
32 htsjdk.variant.variantcontext.writer.BCF2Writer htsjdk.variant.variantcontext.writer.IndexingVariantContextWriter
1056 htsjdk.variant.variantcontext.writer.IndexingVariantContextWriter java.lang.Object htsjdk.variant.variantcontext.writer.VariantContextWriter
33 htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$ADAccessor htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$Accessor
1057 htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$Accessor java.lang.Object
1056 htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$AtomicAccessor htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$Accessor
33 htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$DPAccessor htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$AtomicAccessor
33 htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$GQAccessor htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$AtomicAccessor
33 htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$PLAccessor htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors$Accessor
33 htsjdk.variant.variantcontext.writer.IntGenotypeFieldAccessors java.lang.Object
16433 htsjdk.variant.variantcontext.writer.Options java.lang.Enum
33 htsjdk.variant.variantcontext.writer.SortingVariantContextWriter htsjdk.variant.variantcontext.writer.SortingVariantContextWriterBase
32 htsjdk.variant.variantcontext.writer.SortingVariantContextWriterBase$VCFRecord java.lang.Object
32 htsjdk.variant.variantcontext.writer.SortingVariantContextWriterBase$VariantContextComparator java.lang.Object java.util.Comparator java.io.Serializable
1056 htsjdk.variant.variantcontext.writer.SortingVariantContextWriterBase java.lang.Object htsjdk.variant.variantcontext.writer.VariantContextWriter
32 htsjdk.variant.variantcontext.writer.VCFWriter htsjdk.variant.variantcontext.writer.IndexingVariantContextWriter
1537 htsjdk.variant.variantcontext.writer.VariantContextWriter java.lang.Object java.io.Closeable
4128 htsjdk.variant.variantcontext.writer.VariantContextWriterBuilder$1 java.lang.Object
16433 htsjdk.variant.variantcontext.writer.VariantContextWriterBuilder$OutputType java.lang.Enum
33 htsjdk.variant.variantcontext.writer.VariantContextWriterBuilder java.lang.Object
32 htsjdk.variant.vcf.AbstractVCFCodec$LazyVCFGenotypesParser java.lang.Object htsjdk.variant.variantcontext.LazyGenotypesContext$LazyParser
1057 htsjdk.variant.vcf.AbstractVCFCodec htsjdk.tribble.AsciiFeatureCodec htsjdk.tribble.NameAwareCodec
33 htsjdk.variant.vcf.VCF3Codec htsjdk.variant.vcf.AbstractVCFCodec
32 htsjdk.variant.vcf.VCF3Parser java.lang.Object htsjdk.variant.vcf.VCFLineParser
32 htsjdk.variant.vcf.VCF4Parser java.lang.Object htsjdk.variant.vcf.VCFLineParser
32 htsjdk.variant.vcf.VCFAltHeaderLine$1 java.util.ArrayList
33 htsjdk.variant.vcf.VCFAltHeaderLine htsjdk.variant.vcf.VCFSimpleHeaderLine
33 htsjdk.variant.vcf.VCFCodec htsjdk.variant.vcf.AbstractVCFCodec
4128 htsjdk.variant.vcf.VCFCompoundHeaderLine$1 java.lang.Object
16433 htsjdk.variant.vcf.VCFCompoundHeaderLine$SupportedHeaderLineType java.lang.Enum
1057 htsjdk.variant.vcf.VCFCompoundHeaderLine htsjdk.variant.vcf.VCFHeaderLine htsjdk.variant.vcf.VCFIDHeaderLine
49 htsjdk.variant.vcf.VCFConstants java.lang.Object
32 htsjdk.variant.vcf.VCFContigHeaderLine$1 java.util.LinkedHashMap
33 htsjdk.variant.vcf.VCFContigHeaderLine htsjdk.variant.vcf.VCFSimpleHeaderLine
33 htsjdk.variant.vcf.VCFEncoder java.lang.Object
33 htsjdk.variant.vcf.VCFFileReader java.lang.Object htsjdk.variant.vcf.VCFReader
33 htsjdk.variant.vcf.VCFFilterHeaderLine htsjdk.variant.vcf.VCFSimpleHeaderLine
33 htsjdk.variant.vcf.VCFFormatHeaderLine htsjdk.variant.vcf.VCFCompoundHeaderLine
16433 htsjdk.variant.vcf.VCFHeader$HEADER_FIELDS java.lang.Enum
33 htsjdk.variant.vcf.VCFHeader java.lang.Object htsjdk.beta.plugin.HtsHeader java.io.Serializable
33 htsjdk.variant.vcf.VCFHeaderLine java.lang.Object java.lang.Comparable java.io.Serializable
16433 htsjdk.variant.vcf.VCFHeaderLineCount java.lang.Enum
33 htsjdk.variant.vcf.VCFHeaderLineTranslator java.lang.Object
16433 htsjdk.variant.vcf.VCFHeaderLineType java.lang.Enum
16433 htsjdk.variant.vcf.VCFHeaderVersion java.lang.Enum
1537 htsjdk.variant.vcf.VCFIDHeaderLine java.lang.Object
33 htsjdk.variant.vcf.VCFInfoHeaderLine htsjdk.variant.vcf.VCFCompoundHeaderLine
1537 htsjdk.variant.vcf.VCFIterator java.lang.Object htsjdk.samtools.util.CloseableIterator
32 htsjdk.variant.vcf.VCFIteratorBuilder$BCFInputStreamIterator htsjdk.samtools.util.AbstractIterator htsjdk.variant.vcf.VCFIterator
32 htsjdk.variant.vcf.VCFIteratorBuilder$VCFReaderIterator htsjdk.samtools.util.AbstractIterator htsjdk.variant.vcf.VCFIterator
33 htsjdk.variant.vcf.VCFIteratorBuilder java.lang.Object
1536 htsjdk.variant.vcf.VCFLineParser java.lang.Object
33 htsjdk.variant.vcf.VCFMetaHeaderLine htsjdk.variant.vcf.VCFSimpleHeaderLine
33 htsjdk.variant.vcf.VCFPassThruTextTransformer java.lang.Object htsjdk.variant.vcf.VCFTextTransformer
33 htsjdk.variant.vcf.VCFPedigreeHeaderLine htsjdk.variant.vcf.VCFSimpleHeaderLine
33 htsjdk.variant.vcf.VCFPercentEncodedTextTransformer java.lang.Object htsjdk.variant.vcf.VCFTextTransformer
1537 htsjdk.variant.vcf.VCFReader java.lang.Object java.io.Closeable java.lang.Iterable
33 htsjdk.variant.vcf.VCFRecordCodec java.lang.Object htsjdk.samtools.util.SortingCollection$Codec
33 htsjdk.variant.vcf.VCFSampleHeaderLine htsjdk.variant.vcf.VCFSimpleHeaderLine
33 htsjdk.variant.vcf.VCFSimpleHeaderLine htsjdk.variant.vcf.VCFHeaderLine htsjdk.variant.vcf.VCFIDHeaderLine
32 htsjdk.variant.vcf.VCFStandardHeaderLines$Standards java.lang.Object
33 htsjdk.variant.vcf.VCFStandardHeaderLines java.lang.Object
1537 htsjdk.variant.vcf.VCFTextTransformer java.lang.Object
48 htsjdk.variant.vcf.VCFUtils$HeaderConflictWarner java.lang.Object
33 htsjdk.variant.vcf.VCFUtils java.lang.Object";
