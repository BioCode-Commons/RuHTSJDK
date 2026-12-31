# RuHTSJDK changes

## Unreleased

The Rust port targets [HTSJDK 5.0.0](https://github.com/samtools/htsjdk/tree/fb578787cd8aa2f5b3900b0f3150993d5841e013). The package layout follows the upstream class tree, with public Rust exports in `src/main/rust/lib.rs`.

- Cargo manages the library build and native dependencies.
- Private BAM scans can overlap ordered BGZF decompression with record validation. Checked projections reduce repeated decoding for alignment metrics, duplicate marking and indexing. General readers retain the original fallback for unsupported records.
- BAM writers reuse bounded batches and preserve record order when generating indexes. The default compression backend is unchanged.
- Reuse decoded values in VCF and CRAM processing and avoid redundant work in indexed reads.
- Synchronous and asynchronous BGZF streams now fill Rust read buffers across members like HTSJDK. An empty member ends the current read, so a partial read can be followed by more data. If a later member fails, the reader returns the bytes already copied and reports the error on the next nonempty read.
- BAM detection retries short reads when the four magic bytes span a BGZF boundary. It stops if a read returns no data.
- For gzip-compressed SAM, SamReaderFactory now accepts trailing bytes that do not form another gzip header after a valid member. It still validates compressed data, CRC and uncompressed size for every recognized member. This change leaves BGZF input unchanged.
- BGZF and GZIP use the native libdeflate backend by default.
- [The expression interface](docs/JEXL.md) describes how downstream Rust projects can adapt JEXL expressions.
- [The README](README.md) describes the components available in this revision and known compatibility limits.

See the [RuHTSJDK commit history](https://github.com/BioCode-Commons/RuHTSJDK/commits/main/) for individual batches and [HTSJDK’s release history](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/CHANGELOG.md) for earlier Java releases.
