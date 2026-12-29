// Clean-room unit 10: names of java.io.File.createTempFile.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/temp_file_name.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 10.

#![forbid(unsafe_code)]
//! TF17-1. Set TMPDIR to the desired java.io.tmpdir.
use std::{
    fs::{DirBuilder, OpenOptions},
    hash::{BuildHasher, RandomState},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::SystemTime,
};
#[derive(Debug, PartialEq, Eq)]
pub struct JavaIoError {
    pub class: &'static str,
    pub message: String,
}
type ResultPath = Result<PathBuf, JavaIoError>;
fn error(class: &'static str, msg: impl Into<String>) -> JavaIoError {
    JavaIoError {
        class,
        message: msg.into(),
    }
}
const BAD: &str = "java.lang.IllegalArgumentException";
const IO: &str = "java.io.IOException";
#[derive(Clone, Copy, PartialEq)]
enum Type {
    Legacy,
    File,
    Directory,
}
pub fn create_temp_file(
    prefix: &str,
    suffix: Option<&str>,
    directory: Option<&Path>,
) -> ResultPath {
    create(Type::Legacy, directory, prefix, suffix, None)
}
pub fn nio_create_temp_file(
    directory: Option<&Path>,
    prefix: Option<&str>,
    suffix: Option<&str>,
) -> ResultPath {
    create(Type::File, directory, prefix.unwrap_or(""), suffix, None)
}
pub fn nio_create_temp_directory(directory: Option<&Path>, prefix: Option<&str>) -> ResultPath {
    create(
        Type::Directory,
        directory,
        prefix.unwrap_or(""),
        Some(""),
        None,
    )
}
// T1/T3, rule 3. Never cut through a Unicode scalar.
fn take(s: &str, mut limit: usize) -> &str {
    if s.len() <= limit {
        return s;
    }
    for (i, c) in s.char_indices() {
        if limit < c.len_utf16() {
            return &s[..i];
        }
        limit -= c.len_utf16();
    }
    s
}
fn shorten<'a>(p: &'a str, s: &'a str, d: usize) -> (&'a str, &'a str) {
    let room = 255 - d;
    if p.len() + s.len() <= room {
        return (p, s);
    }
    let n = s.encode_utf16().count();
    let pre = take(p, room.saturating_sub(n).max(3));
    let over = (pre.encode_utf16().count() + n).saturating_sub(room);
    (
        pre,
        take(
            s,
            n.saturating_sub(2 * over)
                .max(if s.starts_with('.') { 4 } else { 0 }),
        ),
    )
}
fn create(
    kind: Type,
    d: Option<&Path>,
    p: &str,
    s: Option<&str>,
    fixed: Option<u64>,
) -> ResultPath {
    // T1, rule 1
    let legacy = kind == Type::Legacy;
    if legacy && p.encode_utf16().take(3).count() < 3 {
        return Err(error(
            BAD,
            format!("Prefix string \"{p}\" too short: length must be at least 3"),
        ));
    }
    let p = if legacy {
        p.trim_end_matches('/').rsplit('/').next().unwrap_or("")
    } else {
        p
    };
    let s = s.unwrap_or(".tmp");
    let default_dir;
    let dir = if let Some(dir) = d {
        dir
    } else {
        default_dir = std::env::temp_dir();
        &default_dir
    };
    for attempt in 0u64.. {
        // T2, rule 2. fixed is only used to replay observed digits in tests.
        let value =
            fixed.unwrap_or_else(|| RandomState::new().hash_one((SystemTime::now(), attempt)));
        if value < 10000 && fixed.is_none() {
            continue;
        }
        let digits = value.to_string();
        let (p, s) = if legacy {
            shorten(p, s, digits.len())
        } else {
            (p, s)
        };
        let name = format!("{p}{digits}{s}");
        let component = name.trim_end_matches('/');
        // T1, rule 4
        if component.contains(['\0', '/']) {
            return Err(if legacy {
                error(IO, format!("Unable to create temporary file, {name}"))
            } else if name.contains('\0') {
                error(
                    "java.nio.file.InvalidPathException",
                    format!("Nul character not allowed: {name}"),
                )
            } else {
                error(BAD, "Invalid prefix or suffix")
            });
        }
        let path = dir.join(component);
        // T1, rule 5
        let result = if kind == Type::Directory {
            DirBuilder::new().mode(0o700).create(&path)
        } else {
            OpenOptions::new()
                .mode(if legacy { 0o666 } else { 0o600 })
                .write(true)
                .create_new(true)
                .open(&path)
                .map(drop)
        };
        match result {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && fixed.is_none() => continue,
            Err(e) => {
                let message = e.to_string();
                let reason = message.split(" (os error").next().unwrap_or(&message);
                if legacy {
                    return Err(error(IO, reason));
                }
                let name = path.to_string_lossy();
                return Err(match e.kind() {
                    std::io::ErrorKind::PermissionDenied => {
                        error("java.nio.file.AccessDeniedException", name)
                    }
                    std::io::ErrorKind::NotFound => {
                        error("java.nio.file.NoSuchFileException", name)
                    }
                    _ => error(
                        "java.nio.file.FileSystemException",
                        format!("{name}: {reason}"),
                    ),
                });
            }
        }
    }
    Err(error(IO, "Unable to create temporary file"))
}
#[cfg(test)]
mod tests;
