/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Seekable streams for local files, provider paths and legacy HTTP(S)/FTP.
//! Legacy connections are opened only when no filesystem provider was chosen.
//! Supplying a metadata-only provider does not grant access to its resources.
#![allow(non_snake_case)]
use super::super::util::{ftp::FTPEndpoint, HttpError, HttpTransport};
use super::{
    ISeekableStreamFactory, SeekableFTPStream, SeekableFileStream, SeekableHTTPStream,
    SeekablePathStream, SeekableStream, SeekableWrapper,
};
use crate::htsjdk::io::{HtsPath, HtsPathError, IOPath};
use std::{
    fmt, io,
    path::Path,
    sync::{Arc, OnceLock, RwLock},
};

#[derive(Debug)]
pub struct SeekableFactoryError {
    class: &'static str,
    message: String,
    cause: Option<Box<dyn std::error::Error + Send + Sync>>,
}
impl SeekableFactoryError {
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
            cause: None,
        }
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> &str {
        &self.message
    }
    pub(super) fn argument(message: &str) -> Self {
        Self::new("java.lang.IllegalArgumentException", message)
    }
    pub(super) fn unsupported(message: impl Into<String>) -> Self {
        Self::new("java.lang.UnsupportedOperationException", message)
    }
    pub(super) fn io(error: io::Error) -> Self {
        let class = error
            .get_ref()
            .and_then(|e| e.downcast_ref::<HttpError>())
            .map_or("java.io.IOException", HttpError::className);
        Self {
            class,
            message: error.to_string(),
            cause: Some(Box::new(error)),
        }
    }
    fn file(path: &Path, error: io::Error) -> Self {
        let reason = match error.kind() {
            io::ErrorKind::NotFound => "No such file or directory",
            io::ErrorKind::PermissionDenied => "Permission denied",
            io::ErrorKind::IsADirectory => "Is a directory",
            _ => return Self::io(error),
        };
        Self {
            class: "java.io.FileNotFoundException",
            message: format!("{} ({reason})", path.display()),
            cause: Some(Box::new(error)),
        }
    }
}
impl From<HtsPathError> for SeekableFactoryError {
    fn from(e: HtsPathError) -> Self {
        Self {
            class: e.className(),
            message: e.to_string(),
            cause: Some(Box::new(e)),
        }
    }
}
impl From<HttpError> for SeekableFactoryError {
    fn from(e: HttpError) -> Self {
        Self {
            class: e.className(),
            message: e.to_string(),
            cause: Some(Box::new(e)),
        }
    }
}
impl From<io::Error> for SeekableFactoryError {
    fn from(e: io::Error) -> Self {
        Self::io(e)
    }
}
impl fmt::Display for SeekableFactoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for SeekableFactoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_deref().map(|e| e as &dyn std::error::Error)
    }
}
type Result<T> = std::result::Result<T, SeekableFactoryError>;
type Instance = Arc<dyn ISeekableStreamFactory>;
static CURRENT: OnceLock<RwLock<Instance>> = OnceLock::new();

#[derive(Debug, Copy, Clone, Default)]
pub struct SeekableStreamFactory;
impl SeekableStreamFactory {
    pub const FILE_SCHEME: &'static str = "file";
    fn current() -> &'static RwLock<Instance> {
        CURRENT.get_or_init(|| RwLock::new(Arc::new(Self)))
    }
    pub fn getInstance() -> Instance {
        Self::current()
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn setInstance(factory: Instance) {
        let previous = std::mem::replace(
            &mut *Self::current().write().unwrap_or_else(|e| e.into_inner()),
            factory,
        );
        drop(previous);
    }
    pub fn isFilePath(path: &str) -> bool {
        !Self::canBeHandledByLegacyUrlSupport(path)
    }
    pub fn canBeHandledByLegacyUrlSupport(path: &str) -> bool {
        ["http://", "https://", "ftp://"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
    }
    pub fn isBeingHandledByLegacyUrlSupport(path: &str) -> Result<bool> {
        Ok(Self::isBeingHandledByLegacyUrlSupportForPath(
            &HtsPath::new(path)?,
        ))
    }
    /// Preserve the provider chosen when creating this identifier.
    pub fn isBeingHandledByLegacyUrlSupportForPath(path: &dyn IOPath) -> bool {
        !path.hasFileSystemProvider()
            && Self::canBeHandledByLegacyUrlSupport(path.getRawInputString())
    }
    /// The upstream default factory skips the wrapper for scheme "file".
    /// Use SeekableWrapper::forStream for channels supplied by a provider.
    /// A legacy URL has no provider and bypasses the wrapper.
    pub fn getStreamForIOPath(
        path: &dyn IOPath,
        wrapper: Option<SeekableWrapper<'_>>,
    ) -> Result<Box<dyn SeekableStream>> {
        let stream =
            Self::getStreamForIOPathWithTransport(path, wrapper, None, FTPEndpoint::default())?;
        Ok(stream)
    }
    /// Select the transport for a single open without changing the global
    /// factory. An HTTP transport does not override a filesystem provider.
    pub fn getStreamForIOPathWithTransport(
        path: &dyn IOPath,
        wrapper: Option<SeekableWrapper<'_>>,
        http: Option<Arc<dyn HttpTransport>>,
        ftp: FTPEndpoint,
    ) -> Result<Box<dyn SeekableStream + Send>> {
        let scheme = path.getScheme();
        let url = path.getRawInputString();
        if !path.hasFileSystemProvider() {
            match scheme {
                "http" | "https" => {
                    let stream = match http {
                        Some(transport) => SeekableHTTPStream::withTransport(url, None, transport),
                        None => SeekableHTTPStream::new(url),
                    };
                    return Ok(Box::new(stream));
                }
                "ftp" => return Ok(Box::new(SeekableFTPStream::withEndpoint(url, None, ftp)?)),
                _ => {}
            }
        }
        if path.hasFileSystemProvider() {
            let network = ["http", "https", "ftp"]
                .iter()
                .any(|s| scheme.eq_ignore_ascii_case(s));
            // File-only transformations cannot consume a remote channel.
            // Reject them before opening the network resource.
            if network && wrapper.as_ref().is_some_and(|w| !w.wraps_stream()) {
                return Err(SeekableFactoryError::unsupported(format!(
                    "No native seekable transport installed for {scheme}"
                )));
            }
            let local = path.toPath()?;
            if scheme == Self::FILE_SCHEME {
                if local.is_dir() {
                    return Err(SeekableFactoryError::file(
                        local,
                        io::ErrorKind::IsADirectory.into(),
                    ));
                }
                return Ok(Box::new(
                    SeekableFileStream::new(local)
                        .map_err(|e| SeekableFactoryError::file(local, e))?,
                ));
            }
            if let Some(provider) = path.openProviderStream() {
                let stream = provider?;
                let stream = match wrapper {
                    Some(w) if w.wraps_stream() => w.applyToStream(stream)?,
                    Some(_) => {
                        return Err(SeekableFactoryError::unsupported(
                            "A file wrapper requires a local file",
                        ))
                    }
                    None => stream,
                };
                return Ok(Box::new(SeekablePathStream::fromProviderStream(
                    local.to_string_lossy(),
                    stream,
                )));
            }
            if network {
                return Err(SeekableFactoryError::unsupported(format!(
                    "No native seekable transport installed for {scheme}"
                )));
            }
            let stream = match wrapper {
                Some(w) if w.wraps_stream() => {
                    let initial = SeekablePathStream::new(local)?;
                    let source = initial.getSource().unwrap_or_default().to_owned();
                    let wrapped = w.applyToStream(Box::new(initial))?;
                    SeekablePathStream::fromProviderStream(source, wrapped)
                }
                Some(w) => SeekablePathStream::withWrapper(local, move |f| w.apply(f))?,
                None => SeekablePathStream::new(local)?,
            };
            return Ok(Box::new(stream));
        }
        Err(SeekableFactoryError::new(
            "htsjdk.tribble.TribbleException",
            format!(
                "Unknown path type. No FileSystemProvider available for {}",
                path.getRawInputString()
            ),
        ))
    }
}
impl ISeekableStreamFactory for SeekableStreamFactory {
    fn getStreamFor(&self, path: &str) -> Result<Box<dyn SeekableStream>> {
        self.getStreamForWithWrapper(path, None)
    }
    fn getOwnedStreamForURL(
        &self,
        external_form: &str,
    ) -> Result<Option<Box<dyn SeekableStream + Send>>> {
        Self::getStreamForIOPathWithTransport(
            &HtsPath::new(external_form)?,
            None,
            None,
            FTPEndpoint::default(),
        )
        .map(Some)
    }
    fn getStreamForWithWrapper(
        &self,
        path: &str,
        wrapper: Option<SeekableWrapper<'_>>,
    ) -> Result<Box<dyn SeekableStream>> {
        Self::getStreamForIOPath(&HtsPath::new(path)?, wrapper)
    }
}
