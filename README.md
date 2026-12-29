# RuHTSJDK

RuHTSJDK is an incremental Rust port of [HTSJDK 5.0.0](https://github.com/samtools/htsjdk/tree/fb578787cd8aa2f5b3900b0f3150993d5841e013) for [RuGATK](https://github.com/BioCode-Commons/RuGATK) and other Rust consumers. The reference version matches [GATK 4.7.0.0](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/build.gradle). The library builds and runs without Java, JNI or a JVM.

The source tree now contains native counterparts for all 796 upstream production files. This is a development snapshot. Some APIs and edge cases still differ from HTSJDK. Review the expression syntax, JavaScript bindings and CRAM indexing limitations below before migrating a caller.

## Available components

The first three source batches include coordinate arithmetic and interval queries, SAM flags and tags, BGZF virtual pointers, in-memory index ranges, Tribble feature types, line I/O, quality conversions, hashing and iterators. Additional components include local seekable streams, binary and little-endian I/O, CRAM integer encodings, interval trees, reference index parsing, and format version types. The third batch adds CIGAR validation and codecs, BGZF I/O, GZI and SBI indexes, index buffers, CRAM bit and CRC streams, data series identifiers and Tribble text readers.
The fourth batch adds CRAM container headers, reference contexts, BAI and CRAI entries, rANS 4x8 and Nx16 codecs, range coding primitives and FQZComp parameter and model types. It also adds SAM stream and index detection, MD5 streams, temporary sorting, file append caching, coordinate-span input, custom gzip output, metrics headers and a stopwatch.

The fifth batch covers SAM program and sequence header records, binary SAM attributes, and CRAM scalar and byte-array codecs. The CRAM encodings select a core bit stream or an external block by content ID. Call `buildReadCodecFrom` or `buildWriteCodecFrom` to resolve the stream against a slice. Call `buildReadCodec` or `buildWriteCodec` when the stream is already selected.

The sixth batch adds SAM headers and sequence dictionaries, text and binary tag conversion, line parsing, in-memory SAM records, pair handling, ordering, duplicate scoring, record iterators, CRAM read features and tag serialization. It also reads positional text lines in buffered spans.

The seventh batch adds BAM record codecs, BAI readers and writers, SAM and BAM output, FASTQ conversion, downsampling, locus and clipping utilities, sequence comparisons and CRAM CRC32 accumulation. For incremental BAI construction, attach the original virtual file span to each aligned record. Use the record iterator overload of `BAMIndexer::createIndex` with its matching header.

The eighth batch adds BED feature codecs, linear and interval indexes, Tabix indexes, SAM record predicates and interval spill records. The linear index defaults to a density threshold of 100 features and an occupied bin width limit of 1,024,000 bases. Use `LinearIndexCreator::withOptimizationLimits` or `LinearIndex::optimizeWithLimits` to override both limits. Set the occupied width limit to zero to disable that check.

The ninth batch adds local FASTA sources, indexed feature readers, GFF3 codecs, interval lists, typed metrics, and the first VCF header and allele types. Indexed FASTA and BGZF FASTA use local FAI and GZI sidecars. A sequential FASTA source reports an unsupported operation for random access. The error carrier exposes the original exception class through `getClassName()`. Use `Defaults::fromProperties` for an independent settings snapshot. Constructing a snapshot leaves process-wide settings unchanged.

The tenth batch includes CRAM block compression, read features, encoding selection, compression headers, data series, content digests and record I/O. Native BZIP2 and XZ streams use Rust codecs. GZIP members use libdeflate by default. Compare decoded output when independent encoders produce different compressed representations. The asynchronous BGZF reader uses a bounded queue and accepts owned input. The numeric parser preserves the JDK diagnostic for a repeated decimal point in the significand.

The eleventh batch adds native local SAM, BAM and CRAM readers, interval and locus iterators, index readers, stream writers and bounded asynchronous writer queues. The default CRAM reference source uses local or caller-supplied resources. Use `ReferenceSource::withNativeDownload` to enable reference downloads. The asynchronous pool releases blocked writers after an error.

The twelfth batch adds VCF headers and metadata, variant and genotype builders, numeric expression helpers, local format conversion and htsget metadata types. HTTP transport is outside the metadata API. Numeric normalization uses the elementary functions of [java-behavior](java-behavior/). The numeric comparison rules below apply to calculated probabilities.

The thirteenth batch adds local paths, seekable HTTP streams, htsget requests, VCF text codecs, variant filters, asynchronous and sorted writers, BCF typed values and plugin support types. HTTP requests use the Rust transport. The transport controls the host and body length and keeps range requests across same-scheme redirects. The compatibility tests use local servers. External storage providers require separate integration testing.

The fourteenth batch adds bundle paths and JSON, read and variant options, binary variant codecs, text and binary variant writers, chain mapping, FTP streams and URL-backed readers. The default `snappy` feature uses the Rust snap crate with Xerial stream framing. Use `--no-default-features --features libdeflate` to disable Snappy while keeping native DEFLATE.

For a variant file with both a Tribble index and a Tabix index, the reference lookup order can vary across JVM launches. The default Rust lookup checks the Tribble index first. Use `resolveIndexWithOrder` to select a specific order. Path extension replacement is intended for ordinary HTS file suffixes. Nested resources and third-party filesystem providers require separate integration tests.

The fifteenth batch adds VCF and BCF readers, variant writer selection and sequence dictionary extraction. The beta plugin interfaces include BAM 1.0, FASTA and VCF codecs. Instantiate the versioned codecs directly. The VCF 4.3 provider supports decoding only.

Local BAM readers can defer auxiliary field decoding until the first tag access. Use `tryGetBinaryAttributes` to distinguish absent tags from malformed data. Materialized records can retain the original bytes, including tag order and integer widths. Before eager decoding, setting a field to null can restore a value from those bytes. Changing a field prevents writers from reusing the original block. Compare BAM output after BGZF decompression.

Use `VariantContextBuilder::makeShared(true)` when changes to a mutable INFO map or filter set must remain visible to previously emitted records. Use `snapshot()` to read the current state. The ordinary `make()` API returns an owned record.

`VariantContextUtils::matchRecord` resolves numeric predicates directly against the site and optional sample. It checks genotype fields and filter labels before falling back to the site. `JEXLMap::forRecord` caches results by compiled expression identity and enumerates entries in registration order. Full JEXL syntax remains outside this numeric profile.

Formatting a lazy BCF record keeps its genotypes encoded. Its diagnostic text uses a process-local identity suffix that can differ between runs.

The final source batch adds the default codec registry, versioned SAM and CRAM plugins, htsget, header merging, examples, type discovery and JavaScript filters. The registry accepts explicit native plugins. The type catalog contains declaration names, access flags and parent relationships. Scanning a directory or JAR reads metadata without executing any bytecode.

The SAM and variant JavaScript filters use Boa to evaluate trusted scripts in a separate realm per filter. They accept the language of Nashorn, ECMAScript 5.1 with a few additions, and a script has the same result as there. A script sees the record and the header as objects with the methods of HTSJDK, and each method runs when the script calls it. Scripts that need Java classes are rejected before the first record. A script can keep state between records and can change a SAM record. Create a separate filter per worker. The engine has a loop limit. It does not provide isolation for untrusted scripts. [Script filters](docs/SCRIPTS.md) lists the available methods and the differences from Nashorn.

See the numeric JEXL contract for direct evaluation against a variant and optional genotype. Both filter implementations operate without Java or a JVM.

An unsorted merge can affect ties in a later query-name sort. HTSJDK uses JVM object identity hashes to interleave the inputs, so its order depends on the JVM. RuHTSJDK treats all records as equal and leaves the order to the merge queue, which then takes turns between two inputs. This is the order of HTSJDK on a HotSpot JVM with `-XX:+UnlockExperimentalVMOptions -XX:hashCode=2`, which gives every object the same hash. `MergingSamRecordIterator::withIdentityHash` accepts other keys. The sorting writer preserves the incoming order of records that compare equal under `SAMRecordQueryNameComparator::compare`. Tied records can therefore appear in a different order even when all fields and duplicate counts match.

Matching query names alone do not imply a tie. Pairing, strand, secondary and supplementary flags, and the `HI` tag can distinguish records. If tie order matters, give both sorting writers the same pre-merged stream.

When duplicate candidates have equal scores, their input order can affect which read Picard's `MarkDuplicates` keeps. Two runs can report the same duplicate counts and retain reads with different bases. This can happen even when each read has a distinct name and no `ZI` tag. In a stream with one record per name, every name already forms a complete group. Setting `ASSUME_SORT_ORDER=queryname` tells Picard to use that grouping without reordering the reads. Synthetic examples demonstrate this possibility but do not establish how often it occurs in real data.

For coordinate-based duplicate marking, merge in coordinate order or run `SortSam` with `SORT_ORDER=coordinate` before `MarkDuplicates`. Coordinate sorting can resolve ties between distinct names. Records that still compare equal can retain their incoming order. For reproducible comparisons, start with the same ordered stream and check the identities and bases of the retained reads as well as the duplicate metrics.

RuHTSJDK uses a stable native hash for each CRAM reference type. In a multi-reference slice, match spans and BAI entries by reference ID. Raw traversal order may vary across runtimes. Unplaced BAI entries come last. Containers sort the entries before serialization.

When rebuilding a multi-reference index, HTSJDK 5.0.0 and RuHTSJDK calculate a mapped span as `end - start`. A query at the last aligned base can miss a read when that base falls in the next index bin. Keep a verified CRAI with its matching CRAM and compare boundary queries against a sequential scan after rebuilding the index.

Use `SAMTextHeaderCodec` to read a header before passing the remaining lines to `SAMLineParser`. Date and numeric conversion default to English number symbols and UTC. Set a fixed time zone offset when rendering dates for a different locale. Header parsing accepts ISO-8601 and common legacy English date formats.

A shallow `SAMRecord` clone shares its read and quality arrays, array-valued tags and any existing transient cache. Assigning a replacement array detaches that field. Drop the guard returned by `getReadBasesMut` or `getBaseQualitiesMut` to publish edits to shallow copies. A borrowed slice keeps its old view until you read the field again. Use `deepCopy` for independent buffers. Its header is shared and the copy has no file source.

A caller can keep a `SAMRecordBuffer` and attach a clone with `setReadBasesBuffer` or `setBaseQualitiesBuffer`. Both fields can share the same array. A new empty buffer represents a distinct zero-length array.

```rust
use ruhtsjdk::htsjdk::samtools::{SAMRecord, SAMRecordBuffer};

let mut record = SAMRecord::new(None);
let mut bases = SAMRecordBuffer::new(vec![b'A']);
record.setReadBasesBuffer(bases.clone());
bases.edit()[0] = b'C'; // The record now reads C.
record.getReadBasesMut().unwrap()[0] = b'G'; // bases.as_slice() now reads G.
```

Use `getReadBasesBuffer` or `getBaseQualitiesBuffer` to share an existing array. Finish each edit before starting another through a different handle. As in HTSJDK, BAM writers can reuse the original encoded bytes after a direct array edit. Reattach the edited handle with the corresponding setter before writing a decoded record to BAM.

The prefetch iterator preserves record order and the order of errors reported by a reader. Closing it waits for any active source read to return. Map traversal can depend on the runtime for keys with many identical hashes. Rely on key and value equality for unordered maps.

Temporary sort files use Snappy when available and otherwise use uncompressed streams. They are private to the running sort. Compressed streams are compared after decoding, including byte order, length and content. The MD5 stream wrappers implement file checksums for compatibility.

The local seekable streams implement read-only access. The reference index reader handles uncompressed five-column FAI files. Rust borrows keep caller-owned streams open. Use owned stream values to transfer responsibility for closing them. Interval trees traverse keys by start and end position. Overlap detectors return sets. Code that needs a particular order for unordered values should sort them explicitly.

Text helpers count Java string offsets in UTF-16 units. Use `wordWrapUtf16` or `wordWrapSingleLineUtf16` to preserve individual UTF-16 units when a line break splits a surrogate pair. The Rust string overloads report an error in that case. A zero width on a nonempty line also returns an error because Java can fail to make progress at that width.

The [JEXL replacement interface for RuGATK](docs/JEXL.md) describes numeric predicates and the supported expression syntax.

The library uses Rust 2021, libdeflater, flate2 with zlib-rs, crc32fast, bzip2, lzma-rust2 and RustCrypto md-5, sha1 and sha2. Where output depends on the Java class library beyond its documentation, the answers come from the package [java-behavior](java-behavior/) of this repository: elementary functions, the order of hash maps, sorts, and the text of numbers. Its documents give the rules and what was compared with the JVM. The default build needs a C compiler. Build it from the repository root with `cargo build --release --locked`. Generate the API reference with `cargo doc --no-deps --locked`.

```rust
use ruhtsjdk::htsjdk::samtools::util::{Interval, Locatable};

let region = Interval::new("chr1", 100, 200);
let window = Interval::new("chr1", 200, 250);
assert!(region.overlaps(Some(&window)));
assert_eq!(region.getIntersectionLength(&window), Ok(1));
```

## BAM encoding and record copies

SAMRecord stores the owned read name and cached CIGAR text as boxed strings. Setters replace these strings in full. Getters keep their borrowed views, including the distinction between an empty and a missing value. Deferred BAM field decoding and the UTF-16 length used for read names are unchanged.

A CIGAR with one operation stores its element inline. Decoding that word from a BAM byte buffer and cloning the resulting CIGAR require no element allocation. Appending a second operation moves the elements into a vector in their original order. The public slice, equality, hashing and debug formatting are unchanged.

The BAM writer streams CIGAR words directly and packs reads of up to 256 bases in a fixed-size buffer. Longer reads use a separate allocation. Both paths check the entire sequence before writing its packed bytes. ASCII names and string tags use the original bytes. Other strings retain Java's UTF-16 length and low-byte conversion.

A shallow copy of a SAM record shares array values. Each record has its own tag list when a caller inspects the nodes or changes the list. Read-only lookups can share the decoded representation until then. A deep copy also copies the arrays.

For unordered BAM tag blocks of at most 256 bytes, the decoder inserts tags into the existing list. Larger unordered blocks use binary search. Both paths preserve the Java reader's behavior after replacing a duplicate tail tag, including errors in subsequent fields.

Records share immutable reference and mate names with their sequence dictionary. A record keeps the resolved name if the header is removed. Strict header assignment retains aliases, while ordinary assignment resolves known aliases to canonical names.

## Source layout and compatibility

Each port keeps the upstream package directory, class name and method spelling where Rust permits it. For example, `src/main/java/htsjdk/samtools/util/CoordMath.java` maps to `src/main/rust/htsjdk/samtools/util/CoordMath.rs`. Overloaded methods identify their Java signatures in source comments. Source correspondence alone does not establish functional equivalence.

The compatibility target covers results, field types, record order, missing values, errors, observable state and index queries. Computed finite floating-point results may differ by one unit in the last place (ULP). Compare adjacent values in the original precision. Compare unmodified fields, stored floating-point bits, integer results, signed zeros, infinities, NaNs, decisions and ordering exactly. Compressed bytes and virtual offsets may differ across encoders. The decoded content must agree, and each index must return the correct records for its own file.

Use the documented checked methods when matching Java exceptions. Rust iterators signal normal exhaustion with `None`. Use explicit close callbacks for resource-owning sources. Text readers use UTF-8 except where a reader specifies byte-oriented ASCII behavior. Labels and bin summaries follow the English reference environment.

## BGZF and large files

The optional `scoped-bgzf` feature exposes `BlockCompressedOutputStream::withScopedBgzfEncoder`. Streams created on the calling thread inside the closure capture the supplied encoder. Returning zero requests a stored block. The previous setting is restored when the closure exits. Existing streams and the default build keep their original encoders.

The default build uses the [libdeflater](https://docs.rs/libdeflater/1.27.1/libdeflater/) bindings to call the C [libdeflate](https://github.com/ebiggers/libdeflate) library directly. This is the default for raw DEFLATE and zlib members created through the codec factories, BGZF reading and writing, and single-member GZIP operations including CRAM GZIP blocks. A Java runtime and JNI are never required. Incremental streams retain their flate2 interface and use zlib-rs. The original `bgzf-libdeflate` feature name remains available as an alias for `libdeflate`.

To disable default features, use `cargo build --release --locked --no-default-features`. Compressor selection can depend on encoded size. Different builds may choose different CRAM compression methods for the same input.

BGZF decoders check the declared sizes and honor the caller's CRC setting. A caller-supplied inflater takes precedence. The writer can emit an uncompressed DEFLATE block when the compressed payload does not fit. Compressed sizes and virtual offsets can change. Always use the index produced for that specific file.

Use `BlockCompressedInputStream::open` to read a local file, or pass a caller-provided seekable stream for another transport. Enable `setCheckCrcs(true)` when the reader must check each member. For an overstated BGZF member size, the compatibility path follows the default HTSJDK libdeflate adapter, which reports the requested output length after successful inflation. CRC checking detects a resulting checksum mismatch.

A damaged member gives the exception of the inflater that the application installed in HTSJDK. `InflaterFactory::new()` follows HTSJDK's own libdeflate inflater. `InflaterFactory::intel()`, also called `forIntelCompatibility()`, follows the inflater of the Intel GKL 0.8.11, which many Java tools install by default. The two accept different damaged members: libdeflate accepts an overstated member size, and the Intel inflater accepts an understated size and a missing end of the DEFLATE stream. Both decode undamaged members with libdeflate, and only members that it does not decode to exactly the stated size are examined again. Two differences remain. The bytes behind the data of a member with an overstated size can differ, because they depend on the libdeflate version. This also applies to the gzip blocks of CRAM files. The Intel mode misses reserved Huffman codes that libdeflate accepts if they occur behind the first DEFLATE block that defines its own codes.

A damaged member can state a size of up to 2 GiB, and a decoder that accepts it has to provide that memory. An application that stands for a Java program can call `heap_limit::request` with the heap of that program and its largest array, and with the memory that reference contigs may keep for later. Sizes that the JVM has no room for then end in its `OutOfMemoryError`, before anything is allocated. The blocks of a CRAM slice are in memory together, so their sum has to fit into the heap. In text, the missing bytes of a member become one long line, of which HTSJDK keeps several copies. There, the memory ends at a line of 30% of the heap, after all lines in front have been returned. This is an estimate: the JVM fails at 10 to 30%.

SAM text in BGZF is requested in the same portions as in HTSJDK. After damage, a caller therefore gets the same lines as from HTSJDK, which can be fewer than the undamaged part holds. An empty member in the middle does not end the text, unless a request starts at it. Then HTSJDK sees an end of input, which can split a line or hide records, and so does this reader. Remove empty members when concatenating such files.

The index buffer named `MemoryMappedFileBuffer` reads from the open file at explicit offsets. It sees in-place edits and keeps the length observed at open. It does not allocate the entire file or require an unsafe memory mapping.

HTSJDK 5.0.0 accumulates the uncompressed offset in a signed 32-bit integer when building a GZI index. The original `GZIIndex::buildIndex`, `createIndex` and `GZIIndexer::new` preserve that behavior. For larger files, use `GZIIndex::buildIndex64` or `GZIIndex::createIndex64`. These extensions use checked signed 64-bit uncompressed offsets and retain the little-endian GZI file format. Existing BGZF virtual pointer and index entry count limits still apply.

Use `BlockCompressedOutputStream::addIndexer64` when writing a new file with an index. This extension omits the implicit first block at offset zero so the reader can load the sidecar directly. The original `addIndexer` and both low-level incremental constructors record every supplied block start, including an explicit zero pair that the upstream reader rejects.

The native CIGAR hash uses stable operator ordinals. For a hash from a particular JVM execution, pass the nine operator identity hashes in BAM opcode order to `hashCodeWithOperatorHashes`. The ordinary equality checks and encoded CIGAR bytes do not depend on those identities.

See [source and licensing notices](NOTICE.md) for upstream attribution.
