# RuHTSJDK

RuHTSJDK is an incremental Rust port of [HTSJDK 5.0.0](https://github.com/samtools/htsjdk/tree/fb578787cd8aa2f5b3900b0f3150993d5841e013) for [RuGATK](https://github.com/BioCode-Commons/RuGATK) and other Rust consumers. The reference version matches [GATK 4.7.0.0](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/build.gradle). Production builds and execution must work without Java, JNI or a JVM.

**Start with the [JEXL replacement interface for RuGATK](docs/JEXL.md).** This repository starts with the integration contract. The first Rust implementation is under validation and is not yet available on this branch.

## Source layout and compatibility

Each port keeps the upstream package directory, class name and method spelling where Rust permits it. For example, `src/main/java/htsjdk/samtools/util/CoordMath.java` maps to `src/main/rust/htsjdk/samtools/util/CoordMath.rs`. Overloaded methods identify their Java signatures in source comments. Source correspondence alone does not establish functional equivalence.

The compatibility target covers results, field types, record order, missing values, errors, observable state and index queries. Numerical outputs require bitwise agreement. Compressed bytes and virtual offsets may differ across encoders. The decoded content must agree, and each index must return the correct records for its own file.

## Integration policy

The port uses a separate, pinned upstream process for differential validation on real inputs. Verification compares outcomes and checks wall time and peak memory. Differences affecting downstream use block acceptance. Test harnesses, input data, measurement logs and reports stay outside the repository. Production changes land in batches of 50 accepted upstream source files, followed by a final remainder. Documentation can be published independently.
