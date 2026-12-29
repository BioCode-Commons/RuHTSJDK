//! Warnings about input that HTSJDK accepts silently although a part of it is
//! probably missing. They change no result.

use super::Log;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Mutex,
};

static KNOWN: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Commands open some files several times. Speak once about each.
pub(crate) fn warn(input: &str, problem: &str) {
    let input = input.strip_prefix("file://").unwrap_or(input);
    if first_time(Path::new(input)) {
        Log::getInstance("htsjdk.samtools.util.InputWarnings").warn([input, " ", problem]);
    }
}

/// For a caller that reports the state of a file itself.
pub(crate) fn silence(path: &Path) {
    first_time(path);
}

fn first_time(path: &Path) -> bool {
    let path = crate::htsjdk::samtools::util::IOUtil::absolutePath(path)
        .unwrap_or_else(|_| path.to_owned());
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    known.insert(path)
}

#[cfg(test)]
pub(crate) fn has_warned(input: &str) -> bool {
    let path = crate::htsjdk::samtools::util::IOUtil::absolutePath(input).unwrap();
    KNOWN.lock().unwrap().contains(&path)
}
