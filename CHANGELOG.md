# RuHTSJDK changes

## Unreleased

The Rust port targets [HTSJDK 5.0.0](https://github.com/samtools/htsjdk/tree/fb578787cd8aa2f5b3900b0f3150993d5841e013). The package layout follows the upstream class tree, with public Rust exports in `src/main/rust/lib.rs`.

- Cargo manages the library build and native dependencies.
- Synchronous and asynchronous BGZF streams now fill Rust read buffers across members like HTSJDK. An empty member ends the current read, so a partial read can be followed by more data. If a later member fails, the reader returns the bytes already copied and reports the error on the next nonempty read.
- BAM detection retries short reads when the four magic bytes span a BGZF boundary. It stops if a read returns no data.
- For gzip-compressed SAM, SamReaderFactory now accepts trailing bytes that do not form another gzip header after a valid member. It still validates compressed data, CRC and uncompressed size for every recognized member. This change leaves BGZF input unchanged.
- BGZF and GZIP use the native libdeflate backend by default.
- Damaged, truncated and empty BGZF members give the exceptions and the partial data of HTSJDK. `InflaterFactory::intel()` selects the behavior of the Intel GKL inflater.
- `heap_limit::request` sets the memory that the sizes stated in a damaged file may take, as the heap of a JVM does: for one array, and for all together. The blocks of a CRAM slice are counted together. A failed allocation is an error and does not end the process.
- Input that ends inside the header of a compressed block, or goes on behind an empty block, is read up to that place, as in HTSJDK. HTSJDK says nothing then. This library logs one warning with the name of the file.
- A gzip block of a CRAM file that holds fewer bytes than it declares is read as in HTSJDK, with zeros for the missing bytes. This library logs one warning with the name of the file, because records can then be wrong. HTSJDK never returns from a block without any data that declares some. Here this is an error.
- Feature files are opened once for the header and once for the records, as in HTSJDK. If the file is a pipe, the second opening lacks what the first one has read. This library logs one warning about that.
- `ReferenceSource` objects of the same FASTA file share the contigs that are in memory. A contig that has to be read again is kept, up to the size `reuse` that `heap_limit::request` states, or 1 GiB without a request. CRAM files whose records are not in the order of their coordinates are written and read much faster, and many CRAM writers at once take less memory.
- Unsorted merges give all records the same key and interleave the inputs in a fixed pattern.
- `CountingLocusIterator` counts the reads at each position without listing them.
- `Iso8601Date::setDefaultTimezone` sets the time zone of dates in headers, metrics and log messages. Without it they are in UTC.
- `FactorySamReader::index_records` with `BAMIndexer::processInput` makes the index of a BAM file without the records that it does not need. `SamReadIterator::into_read_qualities` gives names and qualities, and `ReadEndIterator::with_fragments`, `with_program_ids` and `with_cigar_projection` give more read ends in the short form.
- `SamReaderFactory::makeDefault` keeps the inflater that was the default when the factory was first used, until `setDefaultValidationStringency` is called, as in HTSJDK.
- `BAMIndexer::processInput` refuses a record of an earlier reference also behind a record without a position.
- `throwable::throwable` gives the Java class, message and cause of any error of this crate behind a `dyn Error`.
- [The expression interface](docs/JEXL.md) describes how downstream Rust projects can adapt JEXL expressions.
- A pool of threads compresses the blocks of long BGZF files and pipes: at most 8 threads, or the number passed to `samtools::util::parallelism::request`. The files, their indexes and their digests are the same for every number. A failed write is noticed up to two blocks per thread later than in HTSJDK.
- [The script filters](docs/SCRIPTS.md) give a script the objects and methods of HTSJDK, including the setters of SAMRecord. The result of a script is the value of its last expression statement in any kind of statement, as in Nashorn. What a script can't use here ends it with an error that it can't catch.
- Script filters reject the syntax and the functions of ECMAScript 2015 and later, such as `let` and `Array.prototype.includes`, which Nashorn doesn't have either.
- Script filters test `a || b` and `a && b` inside of a calculation or a comparison as Nashorn does, and stop only if both ways of doing it give different results. Exceptions and return values pass through `finally`. A script with long chains or deep nestings runs on a thread with a larger stack.
- The CRAM writers use the same pool to build and compress containers. The files, their indexes and the errors of refused records are the same for every number of threads. A failed write is noticed up to one container per thread later than in HTSJDK. A writer with a custom map of encodings does not use the pool, and unsorted records seldom gain from it.
- `SortingCollection` uses the pool to encode and compress its sorted runs and to read them ahead for the merge. The files and the merged sequence are the same for every number of threads.
- Equal records of a sort have the order that HTSJDK gives them with the same number of processors. `samtools::util::parallelism::java_processors` counts the processors as Java does.
- The same pool inflates the blocks of a BAM file ahead when a reader iterates over a whole regular file, with every validation stringency. Records, positions and errors stay the same. The numbers of threads that `prepare_sequential_bam_scan`, `prepare_bam_inflate_ahead`, `prepare_packed_bam_scan` and `prepare_bam_text_scan` take have no effect.
- `SortingCollection::newFallible` sorts with a comparator that can fail. It reports the same failure for every number of threads.
- `SAMRecord::hasPendingTagError` tells whether a getter can still report damaged tags, and leaves the report to that getter.
- `IOUtil::getPath` refuses the names that `java.net.URI` refuses, also those with a bracket in the path, `//` without an authority and a scheme with nothing behind it.
- `QueryInterval::optimizeIntervals` and `IntervalList::sort` return a `Result`. Intervals with a negative position can lie 2^31 or more apart. They get the order of HTSJDK, or are refused as there.
- `samtools::util::parallelism::reserve` takes threads out of the pool for an application that runs its own.
- `PackedRecords` and `RecordUnpacker` pass records to other threads as blocks of bytes, so that no thread reads the memory of another one's records.
- `ReadTag::keyType3Bytes` of the CRAM decoder is a method and no longer a field.
- `SAMRecord::appendSAMString` appends the text of a record to a buffer that the caller keeps.
- `held_messages` keeps the warnings of the readers until the caller prints them, and `Log::message` makes one without printing it.
- A failed write to the standard error is ignored, as in Java, and no longer ends the program. `err_println!` and `system_err::SystemErr` do the same for an application.
- `ProgressLogger` does little work for a record that prints no line. `recordRepeated` counts several at once, `untilReport` tells which record prints the next line, and `withoutLog` saves the work for `log`. `record` returns the error of a read name that cannot be read.
- The warnings of the CRAM decoder go through `Log`, as in HTSJDK, with the level, the time and the class.
- A BAM writer of `SAMFileWriterFactory` no longer looks for the terminator in its file after closing. HTSJDK doesn't either, so two writers with one file end without an error.
- `VariantContextWriter::settle` writes all full blocks that the pool still compresses, as `SAMFileWriter::settle` does. A program that has two writers for one file calls it after each record, so that the file does not depend on the threads.
- `SAMFileWriterFactory`, `SamReaderFactory`, `SamFiles`, `CRAMFileReader`, `BAMIndexer`, `SBIIndexMerger`, `Gff3Codec`, `SAMFileHeader::getGroupOrder`, `SAMTextHeaderCodec`, `SAMSequenceDictionary::mergeDictionaries` and `SamFileValidator` log what HTSJDK logs. At the level `DEBUG`, `SortingCollection`, `BlockCompressedOutputStream`, `QualityEncodingDetector` and the loader of Snappy do so too.
- `DeflaterFactory` logs once in a process that libdeflate is used, as in HTSJDK, and so does `InflaterFactory`. The factories of `intel()` stand for those of the Intel GKL and log nothing. `DeflaterFactory` is no longer a unit struct.
- A BAM record keeps its tags encoded until a caller asks for the list. Validation and the getters of single attributes read simple tags in place, and `setAttribute` changes them there. `SAMRecord::set_tags_from` copies several tags of another record at once.
- A record that a sort wrote to a file comes back with its fields encoded, as in HTSJDK. A damaged field fails where it is read. `BAMRecordCodec::decode_spill` and `decode_query_spill` do the same.
- `CRAMCompressionRecord::fromSAMRecord` returns a `CRAMConversionError`, so that the CRAM writer keeps the class of an error of the record.
- These failures have the class and the cause that they have in HTSJDK: writing an interval list, reading a list of files, a missing FASTA index, an index entry for a record that cannot be printed, and a CRAM file without a reference. A linear index with a position behind the last bin below 2^31 ends with an `OutOfMemoryError`, and nothing is written.
- `MetricsFile::read` takes the class of a histogram from the file and converts nothing before the first row, as HTSJDK does. `MetricsFile<ObjectKey>` reads histograms with keys of any class.
- The exception for a name that is no URI has a `URISyntaxException` as its cause.
- `Gff3Codec::tryCanDecode` gives the exceptions that `canDecode` of HTSJDK lets pass.
- `AbstractFeatureReader::openCompressedForReading` opens a compressed feature file as HTSJDK does for the header, so that a damaged place shows behind the same lines.
- The failures of `BEDCodec` have the classes that they have in HTSJDK.
- If a BAM file that is joined or gets a new header cannot be closed, its index is not finished, as in HTSJDK. An output file, index or digest that cannot be opened gives the exception of HTSJDK.
- `TabixReader::fromNamedStreams` takes the name of the index for the warning about its early end.
- A seek of `AsyncBlockCompressedInputStream` to one of several adjacent empty members has the position and the errors of HTSJDK.
- A failed read during the scan of a tabix-indexed file loses the lines that it had, as in HTSJDK. A number that cannot be read is a `NumberFormatException`.
- [The README](README.md) describes the components available in this revision and known compatibility limits.

See the [RuHTSJDK commit history](https://github.com/BioCode-Commons/RuHTSJDK/commits/main/) for individual batches and [HTSJDK’s release history](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/CHANGELOG.md) for earlier Java releases.
