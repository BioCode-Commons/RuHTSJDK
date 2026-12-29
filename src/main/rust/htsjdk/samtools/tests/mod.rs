//! Tests that run a shortcut of this package and the ordinary path, or a simple model of
//! HTSJDK, on random inputs. They use the interfaces of the types, not their parts.
mod container_pool;
mod containers;
mod cram;
mod encoded_records;
#[cfg(target_os = "linux")]
mod failures;
mod frames;
mod index_window;
mod loci;
mod messages;
mod orders;
mod pool;
mod readers;
mod reference;
mod scans;
mod sorting;
mod sparse_query;
mod text;
mod waits;
mod windows;
