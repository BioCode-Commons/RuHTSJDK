# RuHTSJDK

RuHTSJDK is an incremental Rust port of [HTSJDK 5.0.0](https://github.com/samtools/htsjdk/tree/fb578787cd8aa2f5b3900b0f3150993d5841e013) for [RuGATK](https://github.com/BioCode-Commons/RuGATK) and other Rust consumers. The reference version matches [GATK 4.7.0.0](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/build.gradle). Production builds and execution must work without Java, JNI or a JVM.

## Available components

The first three source batches include coordinate arithmetic and interval queries, SAM flags and tags, BGZF virtual pointers, in-memory index ranges, Tribble feature types, line I/O, quality conversions, hashing and iterators. Additional components include local seekable streams, binary and little-endian I/O, CRAM integer encodings, interval trees, reference index parsing, and format version types. The third batch adds CIGAR validation and codecs, BGZF I/O, GZI and SBI indexes, index buffers, CRAM bit and CRC streams, data series identifiers and Tribble text readers. Whole-file BAM, CRAM and VCF support is still in development.

The local seekable streams implement read-only access. The reference index reader handles uncompressed five-column FAI files. Rust borrows keep caller-owned streams open. Use owned stream values to transfer responsibility for closing them. Interval trees traverse keys by start and end position. Overlap detectors return sets. Code that needs a particular order for unordered values should sort them explicitly.

Text helpers count Java string offsets in UTF-16 units. Use `wordWrapUtf16` or `wordWrapSingleLineUtf16` to preserve individual UTF-16 units when a line break splits a surrogate pair. The Rust string overloads report an error in that case. A zero width on a nonempty line also returns an error because Java can fail to make progress at that width.

The [JEXL replacement interface for RuGATK](docs/JEXL.md) describes a separate candidate API.

The library uses Rust 2021, flate2 with its zlib-rs backend, and crc32fast. Build it from the repository root with `cargo build --release --locked`. Generate the API reference with `cargo doc --no-deps --locked`.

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

Use `BlockCompressedInputStream::open` to read a local file, or pass a caller-provided seekable stream for another transport. Enable `setCheckCrcs(true)` when the reader must check each member. The implementation uses Rust codecs and does not load a Java compression library. For an overstated BGZF member size, the compatibility path follows the default HTSJDK libdeflate adapter, which reports the requested output length after successful inflation. CRC checking detects a resulting checksum mismatch. Impossible sizes beyond the DEFLATE expansion bound are rejected before allocation. The index buffer named `MemoryMappedFileBuffer` reads from the open file at explicit offsets. It sees in-place edits and keeps the length observed at open. It does not allocate the entire file or require an unsafe memory mapping.

HTSJDK 5.0.0 accumulates the uncompressed offset in a signed 32-bit integer when building a GZI index. The original `GZIIndex::buildIndex`, `createIndex` and `GZIIndexer::new` preserve that behavior. For larger files, use `GZIIndex::buildIndex64` or `GZIIndex::createIndex64`. These extensions use checked signed 64-bit uncompressed offsets and retain the little-endian GZI file format. Existing BGZF virtual pointer and index entry count limits still apply.

Use `BlockCompressedOutputStream::addIndexer64` when writing a new file with an index. This extension omits the implicit first block at offset zero so the reader can load the sidecar directly. The original `addIndexer` and both low-level incremental constructors record every supplied block start, including an explicit zero pair that the upstream reader rejects.

The native CIGAR hash uses stable operator ordinals. For a hash from a particular JVM execution, pass the nine operator identity hashes in BAM opcode order to `hashCodeWithOperatorHashes`. The ordinary equality checks and encoded CIGAR bytes do not depend on those identities.

## Integration policy

The port uses a separate, pinned upstream process for differential validation on real inputs. Verification compares outcomes and checks wall time and peak memory. Differences affecting downstream use block acceptance. Test harnesses, input data, measurement logs and reports stay outside the repository. Production changes land in batches of 50 accepted upstream source files, followed by a final remainder. Documentation can be published independently.

See [source and licensing notices](NOTICE.md) for upstream attribution.
