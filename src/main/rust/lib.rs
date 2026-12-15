//! Native Rust components corresponding to the HTSJDK 5.0.0 package tree.
#![forbid(unsafe_code)]

pub mod htsjdk {
    pub mod samtools {
        #[path = "AlignmentBlock.rs"]
        mod alignment_block;
        #[path = "BAMFileConstants.rs"]
        mod bam_file_constants;
        #[path = "BAMFileSpan.rs"]
        mod bam_file_span;
        #[path = "Bin.rs"]
        mod bin;
        #[path = "BinWithOffset.rs"]
        mod bin_with_offset;
        #[path = "Chunk.rs"]
        mod chunk;
        #[path = "GenomicIndexUtil.rs"]
        mod genomic_index_util;
        #[path = "LinearIndex.rs"]
        mod linear_index;
        #[path = "QueryInterval.rs"]
        mod query_interval;
        #[path = "ReservedTagConstants.rs"]
        mod reserved_tag_constants;
        #[path = "SAMFileSpan.rs"]
        mod sam_file_span;
        #[path = "SAMFlag.rs"]
        mod sam_flag;
        #[path = "SAMTag.rs"]
        mod sam_tag;
        #[path = "SAMTagUtil.rs"]
        mod sam_tag_util;
        #[path = "ValidationStringency.rs"]
        mod validation_stringency;

        pub use alignment_block::AlignmentBlock;
        pub use bam_file_constants::BAMFileConstants;
        pub use bam_file_span::BAMFileSpan;
        pub use bin::Bin;
        pub use bin_with_offset::BinWithOffset;
        pub use chunk::Chunk;
        pub use genomic_index_util::{CandidateBins, GenomicIndexUtil};
        pub use linear_index::LinearIndex;
        pub use query_interval::QueryInterval;
        pub use reserved_tag_constants::ReservedTagConstants;
        pub use sam_file_span::SAMFileSpan;
        pub use sam_flag::SAMFlag;
        pub use sam_tag::SAMTag;
        pub use sam_tag_util::SAMTagUtil;
        pub use validation_stringency::ValidationStringency;

        pub mod util {
            #[path = "AbstractIterator.rs"]
            mod abstract_iterator;
            #[path = "AsciiWriter.rs"]
            mod ascii_writer;
            #[path = "BlockCompressedFilePointerUtil.rs"]
            mod block_compressed_file_pointer_util;
            #[path = "BufferedLineReader.rs"]
            mod buffered_line_reader;
            #[path = "CloseableIterator.rs"]
            mod closeable_iterator;
            #[path = "CoordMath.rs"]
            mod coord_math;
            #[path = "DelegatingIterator.rs"]
            mod delegating_iterator;
            #[path = "FastLineReader.rs"]
            mod fast_line_reader;
            #[path = "FastqQualityFormat.rs"]
            mod fastq_quality_format;
            #[path = "FileExtensions.rs"]
            mod file_extensions;
            #[path = "Interval.rs"]
            mod interval;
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
            #[path = "Murmur3.rs"]
            mod murmur3;
            #[path = "PeekIterator.rs"]
            mod peek_iterator;
            #[path = "PeekableIterator.rs"]
            mod peekable_iterator;
            #[path = "PositionalOutputStream.rs"]
            mod positional_output_stream;
            #[path = "SamConstants.rs"]
            mod sam_constants;
            #[path = "SolexaQualityConverter.rs"]
            mod solexa_quality_converter;
            #[path = "StringLineReader.rs"]
            mod string_line_reader;

            pub use abstract_iterator::AbstractIterator;
            pub use ascii_writer::AsciiWriter;
            pub use block_compressed_file_pointer_util::BlockCompressedFilePointerUtil;
            pub use buffered_line_reader::BufferedLineReader;
            pub use closeable_iterator::{CloseableIterator, IteratorError, IteratorStream};
            pub use coord_math::CoordMath;
            pub use delegating_iterator::DelegatingIterator;
            pub use fast_line_reader::FastLineReader;
            pub use fastq_quality_format::FastqQualityFormat;
            pub use file_extensions::FileExtensions;
            pub use interval::Interval;
            pub use iterable_adapter::IterableAdapter;
            pub use iterable_once_iterator::IterableOnceIterator;
            pub use iterables::Iterables;
            pub use lazy::{Lazy, LazyInitializer};
            pub use line_reader::LineReader;
            pub use locatable::Locatable;
            pub use location_aware::LocationAware;
            pub use locus::Locus;
            pub use locus_comparator::LocusComparator;
            pub use locus_impl::LocusImpl;
            pub use murmur3::Murmur3;
            pub use peek_iterator::PeekIterator;
            pub use peekable_iterator::PeekableIterator;
            pub use positional_output_stream::PositionalOutputStream;
            pub use sam_constants::SamConstants;
            pub use solexa_quality_converter::SolexaQualityConverter;
            pub use string_line_reader::StringLineReader;
        }
    }

    pub mod tribble {
        #[path = "Feature.rs"]
        mod feature;
        #[path = "FeatureCodecHeader.rs"]
        mod feature_codec_header;
        #[path = "MutableFeature.rs"]
        mod mutable_feature;
        #[path = "NameAwareCodec.rs"]
        mod name_aware_codec;
        #[path = "NamedFeature.rs"]
        mod named_feature;
        #[path = "SimpleFeature.rs"]
        mod simple_feature;

        pub use feature::Feature;
        pub use feature_codec_header::FeatureCodecHeader;
        pub use mutable_feature::MutableFeature;
        pub use name_aware_codec::NameAwareCodec;
        pub use named_feature::NamedFeature;
        pub use simple_feature::SimpleFeature;

        pub mod annotation {
            #[path = "Strand.rs"]
            mod strand;

            pub use strand::Strand;
        }
    }
}
