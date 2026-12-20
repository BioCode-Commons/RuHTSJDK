//! Ordered, non-recursive cleanup of registered paths.
//!
//! Safe standard Rust does not provide JVM-style process shutdown hooks.
//! Keep a single shutdownGuard() in the outer application scope, or call
//! runHooks() during orderly shutdown. A scoped() registry is independent
//! of global shutdown and runs when its owner is dropped.
#![allow(non_snake_case)]
use super::super::Log;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

#[derive(Default)]
struct Paths {
    seen: HashMap<OsString, u64>,
    order: BTreeMap<u64, PathBuf>,
    next: u64,
}
type Registry = Mutex<Option<Paths>>;
static GLOBAL: LazyLock<Registry> = LazyLock::new(|| Mutex::new(Some(Paths::default())));

fn register(paths: &Registry, path: &Path) -> Result<(), &'static str> {
    let mut lock = paths.lock().unwrap_or_else(|p| p.into_inner());
    let entries = lock.as_mut().ok_or("Shutdown in progress")?;
    if !entries.seen.contains_key(path.as_os_str()) {
        let id = entries.next;
        entries.next += 1;
        entries.seen.insert(path.as_os_str().to_owned(), id);
        entries.order.insert(id, path.to_owned());
    }
    Ok(())
}

fn finish(paths: &Registry) {
    let entries = paths.lock().unwrap_or_else(|p| p.into_inner()).take();
    let Some(entries) = entries else { return };
    for path in entries.order.into_values().rev() {
        // Do not follow directory symlinks or descend into unexpected files.
        let result = if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            fs::remove_dir(&path)
        } else {
            fs::remove_file(&path)
        };
        if let Err(e) = result {
            Log::getInstance("DeleteOnExitPathHook").debugWithThrowable(&e, [
                format!("Failed to delete file: {} during shutdown because we encountered an exception.", path.display())
            ]);
        }
    }
}

#[must_use = "Keep the guard alive for the desired cleanup scope."]
pub struct DeleteOnExitPathHook {
    registry: Option<Registry>,
}
impl DeleteOnExitPathHook {
    /// Register in the process-wide list. Repeated registrations retain
    /// their original position, as in Java's LinkedHashSet.
    pub fn add(path: impl AsRef<Path>) -> Result<(), &'static str> {
        register(&GLOBAL, path.as_ref())
    }

    /// A spill that was removed normally must not remove a later file at
    /// the same path. Unregister in logarithmic time even for large sorts.
    pub(crate) fn forgetRemoved(path: &Path) {
        let mut lock = GLOBAL.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(paths) = lock.as_mut() {
            if let Some(id) = paths.seen.remove(path.as_os_str()) {
                paths.order.remove(&id);
            }
        }
    }

    /// Stop accepting registrations before beginning file removal.
    pub fn runHooks() {
        finish(&GLOBAL);
    }

    pub fn shutdownGuard() -> Self {
        Self { registry: None }
    }

    pub fn scoped() -> Self {
        Self {
            registry: Some(Mutex::new(Some(Paths::default()))),
        }
    }

    pub fn register(&self, path: impl AsRef<Path>) -> Result<(), &'static str> {
        register(self.registry.as_ref().unwrap_or(&GLOBAL), path.as_ref())
    }

    pub fn finish(&self) {
        finish(self.registry.as_ref().unwrap_or(&GLOBAL));
    }
}
impl Drop for DeleteOnExitPathHook {
    fn drop(&mut self) {
        self.finish();
    }
}
