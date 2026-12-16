//! Local paths and UTF-8 text used by HTS plugins. Compressed output is BGZF.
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
            let absolute = std::path::absolute(path)
                .map_err(|e| Error::io("Could not resolve local path", e))?;
            let local = HtsPath::new(&absolute.to_string_lossy())?;
            Ok(HtsPath::new(local.getURIString())?)
        })
        .transpose()
    }

    pub fn getStringFromPath(path: &dyn IOPath) -> Result<String> {
        IOPathUtils::getStringFromPath(path).map_err(|error| {
            match error
                .getCause()
                .and_then(|cause| cause.downcast_ref::<io::Error>())
            {
                Some(io_error)
                    if error.className() == "htsjdk.beta.exception.HtsjdkIOException" =>
                {
                    Self::failure(path, io::Error::new(io_error.kind(), io_error.to_string()))
                }
                _ => error,
            }
        })
    }

    pub fn writeStringToPath(path: &dyn IOPath, contents: &str, gzipOutput: bool) -> Result<()> {
        let mut stream = BufWriter::new(path.getOutputStream()?);
        let result = if gzipOutput {
            let file = path.toPath()?;
            BlockCompressedOutputStream::new(stream, Some(file)).and_then(|mut bgzf| {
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
