//! Local paths and provider-backed UTF-8 text used by HTS plugins.
//! Compressed output is BGZF.
//! Temporary paths share the native DeleteOnExitPathHook registry.
#![allow(non_snake_case)]

use crate::htsjdk::{
    beta::io::{bundle::BundleResourceError as Error, IOPathUtils},
    io::{HtsPath, IOPath},
    samtools::util::BlockCompressedOutputStream,
};
use std::{
    io::{self, BufWriter, Write},
    path::Path,
};

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, Default)]
pub struct IOUtils;

impl IOUtils {
    pub fn createTempPath(prefix: &str, suffix: &str) -> Result<HtsPath> {
        IOPathUtils::createTempPath(prefix, suffix)
    }

    pub fn createTempPathIn(
        prefix: &str,
        suffix: Option<&str>,
        directory: impl AsRef<Path>,
    ) -> Result<HtsPath> {
        IOPathUtils::createTempPathIn(prefix, suffix, directory)
    }

    pub fn toHtsPath(path: Option<&Path>) -> Result<Option<HtsPath>> {
        path.map(|path| {
            // An HTTP filesystem Path is an external URI, not a filename
            // relative to the local directory. Do not enable I/O on copy.
            if let Some(raw) = path.to_str() {
                if let Some((scheme, rest)) = raw.split_once("://") {
                    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
                        let uri = if rest
                            .split_once('/')
                            .is_some_and(|(_, tail)| tail.is_empty())
                        {
                            &raw[..raw.len() - 1]
                        } else {
                            raw
                        };
                        return Ok(HtsPath::withHttpPathProvider(uri)?);
                    }
                }
            }
            let absolute = crate::htsjdk::samtools::util::IOUtil::absolutePath(path)
                .map_err(|e| Error::io("Could not resolve local path", e))?;
            let local = HtsPath::new(&absolute.to_string_lossy())?;
            Ok(HtsPath::new(local.getURIString())?)
        })
        .transpose()
    }

    pub fn getStringFromPath(path: &dyn IOPath) -> Result<String> {
        IOPathUtils::read_text(path, "Failed to load reads bundle json from")
    }

    pub fn writeStringToPath(path: &dyn IOPath, contents: &str, gzipOutput: bool) -> Result<()> {
        let mut stream = BufWriter::new(path.getOutputStream()?);
        let result = if gzipOutput {
            // Only a native file may be reopened for the BGZF terminator
            // check. A stream obtained from a URL is never a local path.
            let file = if path.getScheme().eq_ignore_ascii_case("file") {
                Some(path.toPath()?)
            } else {
                None
            };
            BlockCompressedOutputStream::new(stream, file).and_then(|mut bgzf| {
                bgzf.write(contents.as_bytes())?;
                bgzf.close()
            })
        } else {
            stream
                .write_all(contents.as_bytes())
                .and_then(|()| stream.flush())
        };
        result.map_err(|e| Self::failure(path, e))
    }

    fn failure(path: &dyn IOPath, error: io::Error) -> Error {
        Error::io(
            format!(
                "Failed to load reads bundle json from: {}",
                path.getRawInputString()
            ),
            error,
        )
    }
}
