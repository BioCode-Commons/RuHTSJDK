//! Native Rust components corresponding to the HTSJDK 5.0.0 package tree.
#![forbid(unsafe_code)]

pub mod htsjdk {
    pub mod beta {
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

                    pub use bam_codec::BAMCodec;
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
                    #[path = "CRAMDecoderOptions.rs"]
                    mod cram_decoder_options;
                    #[path = "CRAMEncoderOptions.rs"]
                    mod cram_encoder_options;

                    pub use cram_decoder_options::{
                        CRAMDecoderOptions, CRAMOptionsError, PluginReferenceSource,
                    };
                    pub use cram_encoder_options::CRAMEncoderOptions;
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

                    pub use variants_codec_utils::VariantsCodecUtils;
                    pub use vcf_codec::VCFCodec;
                    pub use vcf_decoder::VCFDecoder;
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
        pub use hts_path::{HtsPath, HtsPathError};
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
        #[path = "SQTagUtil.rs"]
        mod sq_tag_util;
        #[path = "StreamInflatingIndexingOutputStream.rs"]
        mod stream_inflating_indexing_output_stream;
        #[path = "TagValueAndUnsignedArrayFlag.rs"]
        mod tag_value_and_unsigned_array_flag;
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
            BAMReaderType,
        };
        pub use bam_file_span::BAMFileSpan;
        pub use bam_file_writer::{BAMFileWriter, BAMOutput};
        pub use bam_index::{BAMIndex, BAMIndexError};
        pub use bam_index_content::BAMIndexContent;
        pub use bam_index_merger::{BAMIndexMergeSource, BAMIndexMerger};
        pub use bam_index_meta_data::BAMIndexMetaData;
        pub use bam_index_validator::{BamIndexValidator, IndexValidationStringency};
        pub use bam_index_writer::BAMIndexWriter;
        pub use bam_indexer::{BAMIndexer, SharedBAMFileSpan};
        pub use bam_iterator_filter::{
            BAMIteratorFilter, FilteringIteratorState, IntervalComparison,
        };
        pub use bam_query_multiple_intervals_iterator_filter::BAMQueryMultipleIntervalsIteratorFilter;
        pub use bam_record::{BAMRecord, BAMRecordError};
        pub use bam_record_codec::BAMRecordCodec;
        pub use bam_starting_at_iterator_filter::BAMStartingAtIteratorFilter;
        pub use bam_stream_writer::{BAMStreamWriter, BAMStreamWriterError};
        pub use bamsbi_indexer::BAMSBIIndexer;
        pub use bin::Bin;
        pub use bin_list::BinList;
        pub use bin_with_offset::BinWithOffset;
        pub use binary_bam_index_writer::BinaryBAMIndexWriter;
        pub use binary_cigar_codec::{BinaryCigarCodec, ByteOrder};
        pub use binary_tag_codec::{BinaryTagCodec, SAMTagCodecError};
        pub use binning_index_builder::{BinningIndexBuilder, FeatureToBeIndexed};
        pub use binning_index_content::{BinningIndexContent, BinningIndexContentBinList};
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
        pub use not_primary_skipping_iterator::NotPrimarySkippingIterator;
        pub use query_interval::QueryInterval;
        pub use random_access_file_buffer::RandomAccessFileBuffer;
        pub use reserved_tag_constants::ReservedTagConstants;
        pub use sam_binary_tag_and_unsigned_array_value::SAMBinaryTagAndUnsignedArrayValue;
        pub use sam_binary_tag_and_value::{SAMBinaryTagAndValue, SAMTagArray, SAMTagValue};
        pub use sam_exception::SAMException;
        pub use sam_file_header::{GroupOrder, PgIdGenerator, SAMFileHeader, SortOrder};
        pub use sam_file_source::SAMFileSource;
        pub use sam_file_span::SAMFileSpan;
        pub use sam_file_validator::{
            SamFileValidationFailure, SamFileValidator, ValidationMetrics,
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
            PrimitiveSamReader, PrimitiveSamReaderToSamReaderAdapter, ReaderImplementation,
            SamReadIterator, SamReader, SamReaderError, SamReaderIndexing, SamReaderType,
        };
        pub use sam_reader_factory::{
            FactorySamReader, SamReaderFactory, SamReaderFactoryError, SamReaderFactoryOption,
        };
        pub(crate) use sam_record::RecordBytes;
        pub use sam_record::{
            SAMAttributeError, SAMAttributeKey, SAMRecord, SAMRecordAttributes, SAMRecordBufferMut,
            SAMRecordError, SAMTagAndValue,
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
                #[path = "ReferenceContext.rs"]
                mod reference_context;
                #[path = "ReferenceContextType.rs"]
                mod reference_context_type;
                #[path = "ReferenceSource.rs"]
                mod reference_source;

                pub use cram_lazy_reference_source::CRAMLazyReferenceSource;
                pub use cram_reference_source::CRAMReferenceSource;
                pub use ena_ref_service::{EnaRefService, EnaResponse};
                pub use gave_up_exception::GaveUpException;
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
                pub use compression_header_encoding_map::CompressionHeaderEncodingMap;
                pub use compressor_cache::CompressorCache;
                pub use compressor_descriptor::CompressorDescriptor;
                pub use container::Container;
                pub use container_header::ContainerHeader;
                pub use cram_codec_model_context::{CRAMCodecModelContext, CodecRecord};
                pub use cram_compression_profile::CRAMCompressionProfile;
                pub use cram_compression_record::CRAMCompressionRecord;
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
                pub use slice::{MultiRefAlignmentSpans, Slice};
                pub use slice_blocks::SliceBlocks;
                pub use slice_blocks_read_streams::SliceBlocksReadStreams;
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
            mod buffered_line_reader;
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
            #[path = "CustomGzipOutputStream.rs"]
            mod custom_gzip_output_stream;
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
            #[path = "Histogram.rs"]
            mod histogram;
            #[path = "HttpUtils.rs"]
            mod http_utils;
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
            pub use binary_codec::BinaryCodec;
            pub use block_compressed_file_pointer_util::BlockCompressedFilePointerUtil;
            pub use block_compressed_input_stream::{
                BlockCompressedInputStream, DecompressedBlock, FileTermination,
            };
            pub use block_compressed_output_stream::{BgzfOutput, BlockCompressedOutputStream};
            pub use block_compressed_stream_constants::BlockCompressedStreamConstants;
            pub use block_gunzipper::BlockGunzipper;
            #[allow(unused_imports)]
            pub(crate) use buffered_line_reader::decode_utf8;
            pub use buffered_line_reader::BufferedLineReader;
            pub use cigar_util::CigarUtil;
            pub use closeable_iterator::{CloseableIterator, IteratorError, IteratorStream};
            pub use closer_util::{Closeable, CloserUtil};
            pub use code_util::CodeUtil;
            pub use collection_util::{
                CollectionSet, CollectionUtil, DefaultingMap, DefaultingMapFactory, MultiMap,
                ObjectToStringComparator, Partitioner,
            };
            pub use comparable_tuple::{ComparableTuple, JavaComparable};
            pub use coord_math::CoordMath;
            pub use coord_span_input_steam::CoordSpanInputSteam;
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
            pub use snappy_loader_internal::{
                SnappyInputStream, SnappyLoaderInternal, SnappyOutputStream,
            };
            pub use solexa_quality_converter::SolexaQualityConverter;
            pub use sorting_collection::{
                SortingCollection, SortingCollectionCodec, SortingCollectionIterator, SortingError,
            };
            pub use sorting_long_collection::SortingLongCollection;
            pub use stop_watch::StopWatch;
            pub use string_line_reader::StringLineReader;
            pub use string_util::StringUtil;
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
                #[path = "LibdeflateDeflater.rs"]
                mod libdeflate_deflater;
                #[path = "LibdeflateInflater.rs"]
                mod libdeflate_inflater;

                pub use deflater_factory::DeflaterFactory;
                pub use inflater_factory::InflaterFactory;
                pub use libdeflate_deflater::LibdeflateDeflater;
                pub use libdeflate_inflater::LibdeflateInflater;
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
        pub use feature_codec::{CodecSource, FeatureCodec};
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
        #[path = "ValidationUtils.rs"]
        mod validation_utils;

        pub use validation_utils::{ValidationError, ValidationTarget, ValidationUtils};
    }

    pub mod variant {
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

            pub use bcf2_codec::{BCF2Codec, BCF2LazyData};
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
            pub use fast_genotype::FastGenotype;
            pub use genotype::{
                Genotype, GenotypeError, VariantAttribute, VariantAttributes, VariantLikelihoods,
            };
            pub use genotype_builder::GenotypeBuilder;
            pub use genotype_jexl_context::GenotypeJEXLContext;
            pub use genotype_likelihoods::{
                GenotypeLikelihoods, GenotypeLikelihoodsAllelePair, GenotypeLikelihoodsError,
            };
            pub use genotype_num_likelihoods_cache::GenotypeNumLikelihoodsCache;
            pub use genotype_type::GenotypeType;
            pub use genotypes_context::{GenotypesContext, GenotypesContextError};
            pub use jexl_map::JEXLMap;
            pub use jexl_missing_value_treatment::JexlMissingValueTreatment;
            pub use lazy_genotypes_context::{LazyData, LazyGenotypesContext, LazyParser};
            pub use simple_allele::SimpleAllele;
            pub use structural_variant_type::StructuralVariantType;
            pub use variant_context::{
                VariantContext, VariantContextError, VariantType, VariantValidation,
            };
            pub use variant_context_builder::{SharedVariantContext, VariantContextBuilder};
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
                #[path = "PassingVariantFilter.rs"]
                mod passing_variant_filter;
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
            pub use vcf_compound_header_line::{
                SupportedHeaderLineType, VCFCompoundHeaderLine, VCFFieldCount,
            };
            pub use vcf_constants::VCFConstants;
            pub use vcf_contig_header_line::VCFContigHeaderLine;
            pub use vcf_encoder::{VCFEncoder, VCFEncoderError};
            pub use vcf_file_reader::VCFFileReader;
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
            pub use vcf_iterator_builder::VCFIteratorBuilder;
            pub use vcf_meta_header_line::VCFMetaHeaderLine;
            pub use vcf_pass_thru_text_transformer::VCFPassThruTextTransformer;
            pub use vcf_pedigree_header_line::VCFPedigreeHeaderLine;
            pub use vcf_percent_encoded_text_transformer::VCFPercentEncodedTextTransformer;
            pub use vcf_reader::VCFReader;
            pub use vcf_record_codec::VCFRecordCodec;
            pub use vcf_sample_header_line::VCFSampleHeaderLine;
            pub use vcf_simple_header_line::VCFSimpleHeaderLine;
            pub use vcf_standard_header_lines::{VCFStandardHeaderLines, VCFStandardRegistry};
            pub use vcf_text_transformer::VCFTextTransformer;
            pub use vcf_utils::{TemporaryIndexedVcf, VCFUtils, VCFUtilsError};
            pub use vcfid_header_line::VCFIDHeaderLine;
        }
    }
}
