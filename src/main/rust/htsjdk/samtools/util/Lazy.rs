//! Thread-safe, on-demand initialization corresponding to HTSJDK 5.0.0.
#![allow(non_snake_case)]

use std::sync::OnceLock;

/// Compatibility with Java's nested `Lazy.LazyInitializer` interface.
/// Ordinary Rust closures act as the modern Supplier constructor argument.
pub trait LazyInitializer<T> {
    fn make(&self) -> T;

    fn get(&self) -> T {
        self.make()
    }
}

impl<T, F: Fn() -> T> LazyInitializer<T> for F {
    fn make(&self) -> T {
        self()
    }
}

pub struct Lazy<T, F: LazyInitializer<T>> {
    initializer: F,
    instance: OnceLock<T>,
}

impl<T, F: LazyInitializer<T>> Lazy<T, F> {
    pub const fn new(initializer: F) -> Self {
        Self {
            initializer,
            instance: OnceLock::new(),
        }
    }

    /// Only successful initialization is cached. A nullable Java result can
    /// be represented by an Option, including a successfully initialized None.
    pub fn get(&self) -> &T {
        self.instance.get_or_init(|| self.initializer.get())
    }

    pub fn isInitialized(&self) -> bool {
        self.instance.get().is_some()
    }
}
