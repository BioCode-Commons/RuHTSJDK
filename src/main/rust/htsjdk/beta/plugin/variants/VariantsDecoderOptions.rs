//! Independently configurable channel transformers for variant and index data.
#![allow(non_snake_case)]

use super::super::{reads::ChannelTransformer, HtsDecoderOptions};

use std::sync::{Arc, Mutex, OnceLock};

// The public getters return borrowed transformers. Pin only callbacks this
// handle has actually returned, so an alias can change its settings without
// invalidating outstanding borrows. Unobserved writes need no history.
struct Borrowed {
    value: ChannelTransformer,
    next: OnceLock<Box<Borrowed>>,
}

impl Drop for Borrowed {
    fn drop(&mut self) {
        let mut rest = self.next.take();
        while let Some(mut entry) = rest {
            rest = entry.next.take();
        }
    }
}

#[derive(Default)]
struct Setting {
    current: Arc<Mutex<Option<ChannelTransformer>>>,
    pinned: OnceLock<Box<Borrowed>>,
}

impl Clone for Setting {
    fn clone(&self) -> Self {
        Self {
            current: self.current.clone(),
            pinned: OnceLock::new(),
        }
    }
}

impl Setting {
    fn get(&self) -> Option<&ChannelTransformer> {
        let guard = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let target = guard.as_ref()?;
        let mut slot = &self.pinned;
        loop {
            let entry = slot.get_or_init(|| {
                Box::new(Borrowed {
                    value: target.clone(),
                    next: OnceLock::new(),
                })
            });
            if Arc::ptr_eq(target, &entry.value) {
                return Some(&entry.value);
            }
            slot = &entry.next;
        }
    }

    fn set(&mut self, value: Option<ChannelTransformer>) {
        // Drop user callbacks outside the lock. Exclusive access also
        // guarantees no one still borrows this handle's previous values.
        let old = {
            let mut guard = self.current.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *guard, value)
        };
        drop(self.pinned.take());
        drop(old);
    }
}

/// Clones refer to the same options, as does the decoder's options getter.
#[derive(Default, Clone)]
pub struct VariantsDecoderOptions {
    variants: Setting,
    index: Setting,
}
impl HtsDecoderOptions for VariantsDecoderOptions {}
impl VariantsDecoderOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn getVariantsChannelTransformer(&self) -> Option<&ChannelTransformer> {
        self.variants.get()
    }
    pub fn setVariantsChannelTransformer(
        &mut self,
        transformer: Option<ChannelTransformer>,
    ) -> &mut Self {
        self.variants.set(transformer);
        self
    }
    pub fn getIndexChannelTransformer(&self) -> Option<&ChannelTransformer> {
        self.index.get()
    }
    pub fn setIndexChannelTransformer(
        &mut self,
        transformer: Option<ChannelTransformer>,
    ) -> &mut Self {
        self.index.set(transformer);
        self
    }
}
