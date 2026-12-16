//! Ordered, non-recursive cleanup of registered paths.
//!
//! Safe standard Rust does not provide JVM-style process shutdown hooks.
//! Keep a single shutdownGuard() in the outer application scope, or call
//! runHooks() during orderly shutdown. A scoped() registry is independent
//! of global shutdown and runs when its owner is dropped.
#![allow(non_snake_case)]
use super::super::Log;
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

#[derive(Default)]
struct Paths {
    seen: HashSet<OsString>,
    order: Vec<PathBuf>,
}
type Registry = Mutex<Option<Paths>>;
static GLOBAL: LazyLock<Registry> = LazyLock::new(|| Mutex::new(Some(Paths::default())));

fn register(paths: &Registry, path: &Path) -> Result<(), &'static str> {
    let mut lock = paths.lock().unwrap_or_else(|p| p.into_inner());
    let entries = lock.as_mut().ok_or("Shutdown in progress")?;
    if entries.seen.insert(path.as_os_str().to_owned()) {
        entries.order.push(path.to_owned());
    }
    Ok(())
}

fn finish(paths: &Registry) {
    let entries = paths.lock().unwrap_or_else(|p| p.into_inner()).take();
    let Some(entries) = entries else { return };
    for path in entries.order.into_iter().rev() {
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
