# RuHTSJDK

RuHTSJDK is an incremental Rust port of [HTSJDK 5.0.0](https://github.com/samtools/htsjdk/tree/fb578787cd8aa2f5b3900b0f3150993d5841e013) for [RuGATK](https://github.com/BioCode-Commons/RuGATK) and other Rust consumers. The reference version matches [GATK 4.7.0.0](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/build.gradle). Production builds and execution must work without Java, JNI or a JVM.

## Available components

The first three source batches include coordinate arithmetic and interval queries, SAM flags and tags, BGZF virtual pointers, in-memory index ranges, Tribble feature types, line I/O, quality conversions, hashing and iterators. Additional components include local seekable streams, binary and little-endian I/O, CRAM integer encodings, interval trees, reference index parsing, and format version types. The third batch adds CIGAR validation and codecs, BGZF I/O, GZI and SBI indexes, index buffers, CRAM bit and CRC streams, data series identifiers and Tribble text readers.
The fourth batch adds CRAM container headers, reference contexts, BAI and CRAI entries, rANS 4x8 and Nx16 codecs, range coding primitives and FQZComp parameter and model types. It also adds SAM stream and index detection, MD5 streams, temporary sorting, file append caching, coordinate-span input, custom gzip output, metrics headers and a stopwatch.

The fifth batch covers SAM program and sequence header records, binary SAM attributes, and CRAM scalar and byte-array codecs. The CRAM encodings select a core bit stream or an external block by content ID. Call `buildReadCodecFrom` or `buildWriteCodecFrom` to resolve the stream against a slice. Call `buildReadCodec` or `buildWriteCodec` when the stream is already selected.

The sixth batch adds SAM headers and sequence dictionaries, text and binary tag conversion, line parsing, in-memory SAM records, pair handling, ordering, duplicate scoring, record iterators, CRAM read features and tag serialization. It also reads positional text lines in buffered spans. Whole-file BAM, CRAM and VCF support is still in development.

Use `SAMTextHeaderCodec` to read a header before passing the remaining lines to `SAMLineParser`. Date and numeric conversion default to English number symbols and UTC. Set a fixed time zone offset when rendering dates for a different locale. Header parsing accepts ISO-8601 and common legacy English date formats.

A shallow `SAMRecord` clone shares its read and quality arrays, array-valued tags and any existing transient cache. Assigning a replacement array detaches that field. Drop the guard returned by `getReadBasesMut` or `getBaseQualitiesMut` to publish edits to shallow copies. A borrowed slice keeps its old view until you read the field again. Use `deepCopy` for independent buffers. Its header is shared and the copy has no file source.

The prefetch iterator preserves record order and the order of errors reported by a reader. Closing it waits for any active source read to return. Map traversal can depend on the runtime for keys with many identical hashes. Rely on key and value equality for unordered maps.

Temporary sort files use the uncompressed stream format. They are private to the running sort. Compressed streams are compared after decoding, including byte order, length and content. The MD5 stream wrappers implement file checksums for compatibility.

The local seekable streams implement read-only access. The reference index reader handles uncompressed five-column FAI files. Rust borrows keep caller-owned streams open. Use owned stream values to transfer responsibility for closing them. Interval trees traverse keys by start and end position. Overlap detectors return sets. Code that needs a particular order for unordered values should sort them explicitly.

Text helpers count Java string offsets in UTF-16 units. Use `wordWrapUtf16` or `wordWrapSingleLineUtf16` to preserve individual UTF-16 units when a line break splits a surrogate pair. The Rust string overloads report an error in that case. A zero width on a nonempty line also returns an error because Java can fail to make progress at that width.

The [JEXL replacement interface for RuGATK](docs/JEXL.md) describes a separate candidate API.

The library uses Rust 2021, flate2 with its zlib-rs backend, crc32fast and RustCrypto md-5. Build it from the repository root with `cargo build --release --locked`. Generate the API reference with `cargo doc --no-deps --locked`.

```rust
use ruhtsjdk::htsjdk::samtools::util::{Interval, Locatable};

let region = Interval::new("chr1", 100, 200);
let window = Interval::new("chr1", 200, 250);
assert!(region.overlaps(Some(&window)));
assert_eq!(region.getIntersectionLength(&window), Ok(1));
```

## Source layout and compatibility

Each port keeps the upstream package directory, class name and method spelling where Rust permits it. For example, `src/main/java/htsjdk/samtools/util/CoordMath.java` maps to `src/main/rust/htsjdk/samtools/util/CoordMath.rs`. Overloaded methods identify their Java signatures in source comments. Source correspondence alone does not establish functional equivalence.

The compatibility target covers results, field types, record order, missing values, errors, observable state and index queries. Numerical outputs require bitwise agreement. Compressed bytes and virtual offsets may differ across encoders. The decoded content must agree, and each index must return the correct records for its own file.

Use the documented checked methods when matching Java exceptions. Rust iterators signal normal exhaustion with `None`. Use explicit close callbacks for resource-owning sources. Text readers use UTF-8 except where a reader specifies byte-oriented ASCII behavior. Labels and bin summaries follow the English reference environment.

## BGZF and large files

The default build uses the pure Rust zlib-rs backend. To use the optional native [libdeflate](https://github.com/ebiggers/libdeflate) backend for BGZF members, build with `cargo build --release --locked --features bgzf-libdeflate`. This enables the [libdeflater](https://docs.rs/libdeflater/1.27.1/libdeflater/) Rust bindings and requires a C compiler at build time. Neither configuration loads a JVM. A custom inflater takes precedence. The streaming flate2 interfaces and ordinary gzip streams keep their default backend.

With the feature enabled, BGZF decoders still check the declared sizes and honor the caller's CRC setting. Rejected members fall back to the streaming decoder for compatible errors. The encoder keeps the same logical block boundaries when a member would exceed 64 KiB. Compressed sizes and virtual offsets can change. Always use the index produced for that specific file.

Use `BlockCompressedInputStream::open` to read a local file, or pass a caller-provided seekable stream for another transport. Enable `setCheckCrcs(true)` when the reader must check each member. For an overstated BGZF member size, the compatibility path follows the default HTSJDK libdeflate adapter, which reports the requested output length after successful inflation. CRC checking detects a resulting checksum mismatch. Impossible sizes beyond the DEFLATE expansion bound are rejected before allocation. The index buffer named `MemoryMappedFileBuffer` reads from the open file at explicit offsets. It sees in-place edits and keeps the length observed at open. It does not allocate the entire file or require an unsafe memory mapping.

HTSJDK 5.0.0 accumulates the uncompressed offset in a signed 32-bit integer when building a GZI index. The original `GZIIndex::buildIndex`, `createIndex` and `GZIIndexer::new` preserve that behavior. For larger files, use `GZIIndex::buildIndex64` or `GZIIndex::createIndex64`. These extensions use checked signed 64-bit uncompressed offsets and retain the little-endian GZI file format. Existing BGZF virtual pointer and index entry count limits still apply.

Use `BlockCompressedOutputStream::addIndexer64` when writing a new file with an index. This extension omits the implicit first block at offset zero so the reader can load the sidecar directly. The original `addIndexer` and both low-level incremental constructors record every supplied block start, including an explicit zero pair that the upstream reader rejects.

The native CIGAR hash uses stable operator ordinals. For a hash from a particular JVM execution, pass the nine operator identity hashes in BAM opcode order to `hashCodeWithOperatorHashes`. The ordinary equality checks and encoded CIGAR bytes do not depend on those identities.

## Integration policy

The port uses a separate, pinned upstream process for differential validation on real inputs. Each new or changed feature must pass the ordinary workload and a 10x workload before release. Both use eight servers with different inputs and three alternating Java/Rust pairs per server. Each pair must agree on decoded results, record order, numerical values, error behavior and applicable index lookups. A measured run includes process startup. Record the median elapsed time and the highest peak RSS across the three runs on each server.

For repeated workloads, run the same operations ten times in one process and check every pass against the ordinary output. Label these results as repeated work. For data scaling, select a continuous sequence of complete input blocks with approximately ten times as many decoded bytes, and report the input size separately. Keep index scans below the compatibility limit unless specifically validating the 64-bit extension.

Differences affecting downstream use block acceptance. Test harnesses, input data, measurement logs and reports stay outside the repository. Production changes land in batches of 50 accepted upstream source files, followed by a final remainder. Documentation can be published independently.

See [source and licensing notices](NOTICE.md) for upstream attribution.
