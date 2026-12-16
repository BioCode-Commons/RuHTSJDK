# Contributing to RuHTSJDK

## Finding the matching implementation

Use [HTSJDK 5.0.0](https://github.com/samtools/htsjdk/tree/fb578787cd8aa2f5b3900b0f3150993d5841e013) as the reference. A Java class under `src/main/java/htsjdk` usually has a Rust counterpart with the same package path and basename under `src/main/rust/htsjdk`. Register modules and public exports in `src/main/rust/lib.rs`. Preserve the license notices on adapted files. See [NOTICE.md](NOTICE.md) for attribution.

## Building the library

Use a Rust toolchain with Cargo, Clippy and rustfmt. The default compression backend also needs a C compiler. Run these commands from the repository root.

```sh
cargo build --release --locked
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo doc --locked --no-deps
```

Keep runtime dependencies native. The build uses the lockfile and does not launch a JVM. Build and document the public API with Cargo. A downstream project can use a path dependency or pin a Git revision.

## Describing a change

Explain which upstream method or behavior the change covers. Report the input format, data size, relevant options and the observed output. Include a small, shareable reproduction when possible. Keep private samples, read identifiers, credentials and local file paths out of public issues.

Describe any observable difference, including differences caused by dependencies. Explain how a caller can detect it. Include the affected build revision and the scope of the comparison. See the [RuGATK expression interface](docs/JEXL.md) for expression compatibility.

## Submitting changes

Use a short commit title that names the behavior being changed. Update the relevant English documentation and include a compatibility summary in the pull request. Keep the original upstream test sources, fixtures and private verification artifacts outside this repository.
