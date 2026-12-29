# Source and licensing notices

RuHTSJDK adapts [HTSJDK 5.0.0](https://github.com/samtools/htsjdk/tree/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk). The corresponding upstream Java source for each port has the same package and base filename. The Rust files retain the copyright and license notices present in those sources. The port changes the implementation language, represents Java interfaces with Rust traits, and uses native ownership and error handling.

The [Murmur3](src/main/rust/htsjdk/samtools/util/Murmur3.rs) implementation adapts the [HTSJDK version](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/samtools/util/Murmur3.java) of code from the Guava Authors. The file retains its original attribution. Its [Apache License, Version 2.0](LICENSES/Apache-2.0.txt) is included here. The Rust port uses explicit wrapping arithmetic and an iterator over UTF-16 code units.

The Rust adaptations of `MutableInt`, `CountingInputStream` and `InputStreamUtils` retain their [Apache License, Version 2.0](LICENSES/Apache-2.0.txt) notices. These files use native integer and stream types in place of their Java counterparts.

The [seekable file stream](src/main/rust/htsjdk/samtools/seekablestream/SeekableFileStream.rs) and [Tribble index interval](src/main/rust/htsjdk/tribble/index/interval/Interval.rs) retain the upstream [GNU Lesser General Public License, version 2.1](LICENSES/LGPL-2.1.txt) notices. RuHTSJDK adapted these two files to Rust on 15 December 2026, using Rust file ownership and optional index blocks.

The Rust adaptations of the CRAM bit interfaces, default bit streams, data series, encoding IDs and block enums retain their [Apache License, Version 2.0](LICENSES/Apache-2.0.txt) notices. These ports use Rust traits, enums and checked stream operations.

The [ASCII line reader](src/main/rust/htsjdk/tribble/readers/AsciiLineReader.rs) and [positional buffered stream](src/main/rust/htsjdk/tribble/readers/PositionalBufferedStream.rs) retain their upstream [GNU Lesser General Public License, version 2.1](LICENSES/LGPL-2.1.txt) notices. RuHTSJDK adapted both files on 15 December 2026 to support Rust streams and explicit byte positions.

The CRAM header and descriptor types, stream codecs, Huffman, Golomb and external encoding ports retain the source notices supplied with HTSJDK. Where indicated in each file, the [Apache License, Version 2.0](LICENSES/Apache-2.0.txt) applies. The Rust adaptations use explicit stream lifetimes, content-ID lookups and typed errors.

The Rust adaptations of the CRAM read feature classes and `ReadTag` retain their [Apache License, Version 2.0](LICENSES/Apache-2.0.txt) notices. They use Rust byte buffers, typed tags and explicit error values.

The BAM, FASTQ, downsampling, sequence and CRAM digest adaptations retain the upstream source notices. The default DEFLATE backend uses the Rust `libdeflater` bindings and the C `libdeflate` library. Their source distributions include their respective licenses.

The [Intel inflater model](src/main/rust/htsjdk/samtools/util/zip/IntelInflater.rs) reproduces the decoding rules and messages of the inflater in the [Intel Genomics Kernel Library 0.8.11](https://github.com/Intel-HLS/GKL/tree/0.8.11) (MIT License, retained in the file) and of the igzip decoder of the Intel Intelligent Storage Acceleration Library contained in it. The Rust code is written anew. It includes the header of igzip's default Huffman tables. The [BSD license of ISA-L](LICENSES/ISA-L.txt) applies to that part. The files that the model follows, `igzip_inflate.c` and `hufftables_c.c`, state the years 2011 to 2016, the license file of ISA-L 2011 to 2017. The function that decodes one Huffman code is an altered version of the one in `puff.c` by Mark Adler, which is part of zlib. Its [license](LICENSES/puff.txt) applies to that function.

The Tribble indexing, BED, Tabix, interval codec and SAM filter ports retain the applicable upstream source notices.

The FASTA, Tribble, GFF3, metrics, utilities, and VCF ports retain their applicable upstream source notices.

The CRAM and asynchronous BGZF ports retain the corresponding HTSJDK source notices. The external Rust dependencies and versions are listed in Cargo.lock.

The alignment reader, writer, index and asynchronous I/O ports retain their applicable HTSJDK notices.

The variant data types, VCF helpers and conversion utilities retain the applicable HTSJDK notices. The dependency versions are listed in Cargo.lock.

The path, HTTP, htsget, variant, BCF and plugin modules retain their applicable HTSJDK notices.

The stream, variant, bundle, query and mapping modules retain their applicable HTSJDK notices. The snap crate provides raw Snappy blocks.

The VCF readers, variant writer builder, dictionary utilities, examples and beta BAM, FASTA and VCF codecs retain their applicable HTSJDK notices. Their dependency versions are recorded in Cargo.lock.

The type catalog is derived from HTSJDK 5.0.0 declaration metadata. The zip crate reads archive entries and Boa provides the native JavaScript interpreter. Applicable upstream notices are retained in the source files.

The package [java-behavior](java-behavior/) is written anew from public documentation and from the answers of a running JVM. Its [log1p and expm1](java-behavior/src/math/fdlibm.rs) translate fdlibm 5.3: Copyright (C) 1993, 2004 by Sun Microsystems, Inc. All rights reserved. Permission to use, copy, modify, and distribute this software is freely granted, provided that this notice is preserved. The file retains both original [notices](LICENSES/fdlibm.txt). The [character tables](java-behavior/src/regex/data) of its regular expressions are made from the Unicode Character Database 13.0, Copyright © 1991-2023 Unicode, Inc. The [Unicode License](LICENSES/Unicode-3.0.txt) applies to them.
