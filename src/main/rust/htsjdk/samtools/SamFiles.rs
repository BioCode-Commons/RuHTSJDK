//! Locate alignment indexes using HTSJDK's suffix priority and symlink fallback.
#![allow(non_snake_case)]

use super::util::{FileExtensions as Ext, IOUtil};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default)]
pub struct SamFiles;

impl SamFiles {
    pub const fn new() -> Self {
        Self
    }

    /// Both File and Path overloads accept local paths. Only regular files
    /// qualify, and a nearby index wins over one by a symlink's target.
    pub fn findIndex(sam_path: impl AsRef<Path>) -> Option<PathBuf> {
        Self::findIndexWithWarning(sam_path, |message| {
            let _ = writeln!(std::io::stderr().lock(), "WARNING\tSamFiles\t{message}");
        })
    }

    /// Supply a logging hook for the warning when the canonical name succeeds.
    pub fn findIndexWithWarning(
        sam_path: impl AsRef<Path>,
        mut warn: impl FnMut(&str),
    ) -> Option<PathBuf> {
        let original = IOUtil::java_file(sam_path.as_ref());
        let path = original.as_path();
        if let Some(found) = look_for_index(path) {
            return Some(found);
        }
        let target = path.canonicalize().ok()?;
        let index = look_for_index(&target)?;
        let absolute = IOUtil::file_absolute_path(path);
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
    // Path::with_file_name drops a trailing "." in the parent. Java
    // resolveSibling preserves that component in the returned index path.
    #[cfg(unix)]
    let (parent, name) = {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let bytes = path.as_os_str().as_bytes();
        let start = bytes.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
        if start == bytes.len() {
            return None;
        }
        (
            Path::new(OsStr::from_bytes(&bytes[..start])),
            OsStr::from_bytes(&bytes[start..]),
        )
    };
    #[cfg(not(unix))]
    let (parent, name) = (path.parent()?, path.file_name()?);
    let name = name.to_string_lossy();
    let sibling = |stem: &str, extension: &str| {
        let candidate = parent.join(format!("{stem}{extension}"));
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
