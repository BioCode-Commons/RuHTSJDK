// Clean-room unit 03: iteration order of java.util.concurrent.ConcurrentHashMap.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/concurrent_hash_map.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 03.

//! Boundary with the key provider. See MODEL rule 1, D1 and E1.

/// Implement the Java equality relation on stable keys. Equal keys must
/// have identical Java hash codes for their entire lifetime in the map.
pub trait JavaKey {
    fn java_hash_code(&self) -> i32;
    fn java_equals(&self, other: &Self) -> bool;
}

impl JavaKey for i32 {
    fn java_hash_code(&self) -> i32 {
        *self
    }
    fn java_equals(&self, other: &Self) -> bool {
        self == other
    }
}
