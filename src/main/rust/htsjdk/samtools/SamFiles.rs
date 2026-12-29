//! Locate alignment indexes using HTSJDK's suffix priority and symlink fallback.
#![allow(non_snake_case)]

use super::util::{FileExtensions as Ext, Log};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default)]
pub struct SamFiles;

impl SamFiles {
    pub const fn new() -> Self {
        Self
    }

    /// File.lastModified has millisecond precision and returns zero on failure.
    pub(super) fn lastModified(path: &Path) -> i128 {
        let Ok(time) = path.metadata().and_then(|m| m.modified()) else {
            return 0;
        };
        match time.duration_since(std::time::UNIX_EPOCH) {
            Ok(t) => t.as_millis() as i128,
            Err(e) => (-(e.duration().as_nanos() as i128)).div_euclid(1_000_000),
        }
    }

    /// Both File and Path overloads accept local paths. Only regular files
    /// qualify, and a nearby index wins over one by a symlink's target.
    pub fn findIndex(sam_path: impl AsRef<Path>) -> Option<PathBuf> {
        Self::findIndexWithWarning(sam_path, |message| {
            Log::getInstance("SamFiles").warn([message]);
        })
    }

    /// Supply a logging hook for the warning when the canonical name succeeds.
    pub fn findIndexWithWarning(
        sam_path: impl AsRef<Path>,
        mut warn: impl FnMut(&str),
    ) -> Option<PathBuf> {
        let path = sam_path.as_ref();
        if let Some(found) = look_for_index(path) {
            return Some(found);
        }
        let target = path.canonicalize().ok()?;
        let index = look_for_index(&target)?;
        let absolute = crate::htsjdk::samtools::util::IOUtil::absolutePath(path)
            .unwrap_or_else(|_| path.to_owned());
        warn(&format!(
            "The index file {} was found by resolving the canonical path of a symlink: {} -> {}",
            index.display(),
            absolute.display(),
            target.display()
        ));
        Some(index)
    }
}

fn look_for_index(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy();
    let sibling = |stem: &str, extension: &str| {
        let candidate = path.with_file_name(format!("{stem}{extension}"));
        candidate.is_file().then_some(candidate)
    };
    let preferred = if let Some(stem) = name.strip_suffix(Ext::BAM) {
        sibling(stem, Ext::BAI_INDEX).or_else(|| sibling(stem, Ext::CSI))
    } else if let Some(stem) = name.strip_suffix(Ext::CRAM) {
        sibling(stem, Ext::CRAM_INDEX).or_else(|| sibling(&name, Ext::CRAM_INDEX))
    } else {
        None
    };
    preferred
        .or_else(|| sibling(&name, Ext::BAI_INDEX))
        .or_else(|| sibling(&name, Ext::CSI))
}
