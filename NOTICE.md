# Source and licensing notices

RuHTSJDK adapts [HTSJDK 5.0.0](https://github.com/samtools/htsjdk/tree/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk). The corresponding upstream Java source for each port has the same package and base filename. The Rust files retain the copyright and license notices present in those sources. The port changes the implementation language, represents Java interfaces with Rust traits, and uses native ownership and error handling.

The [Murmur3](src/main/rust/htsjdk/samtools/util/Murmur3.rs) implementation adapts the [HTSJDK version](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/samtools/util/Murmur3.java) of code from the Guava Authors. The file retains its original attribution. Its [Apache License, Version 2.0](LICENSES/Apache-2.0.txt) is included here. The Rust port uses explicit wrapping arithmetic and an iterator over UTF-16 code units.
