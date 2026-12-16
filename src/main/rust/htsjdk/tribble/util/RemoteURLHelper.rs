//! Protocol-based URL helper delegation. The built-in transport handles
//! HTTP and HTTPS. Another protocol can be supplied by a URLHelperFactory.
#![allow(non_snake_case)]
use super::{HTTPHelper, URLHelper, URLHelperFactory, URLInputStream};
use crate::htsjdk::samtools::util::{HttpError, HttpTransport, NativeHttpTransport};
use std::sync::Arc;

pub struct RemoteURLHelper {
    helper: Box<dyn URLHelper>,
}
impl RemoteURLHelper {
    pub fn new(url: &str) -> Result<Self, HttpError> {
        Self::withTransport(url, Arc::new(NativeHttpTransport))
    }
    pub fn withTransport(url: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, HttpError> {
        let protocol = url
            .split_once(':')
            .map_or("", |(s, _)| s)
            .to_ascii_lowercase();
        if protocol == "http" || protocol == "https" {
            Ok(Self {
                helper: Box::new(HTTPHelper::withTransport(url, transport)),
            })
        } else if protocol.starts_with("ftp") {
            Err(HttpError::new(
                "java.lang.UnsupportedOperationException",
                "FTP transport is not installed",
            ))
        } else {
            Err(HttpError::new(
                "java.lang.IllegalArgumentException",
                format!("Unable to create helper for url with protocol {protocol}"),
            ))
        }
    }
    pub fn withFactory(url: &str, factory: &dyn URLHelperFactory) -> Result<Self, HttpError> {
        Ok(Self {
            helper: factory.getHelper(url)?,
        })
    }
}
impl URLHelper for RemoteURLHelper {
    fn getUrl(&self) -> &str {
        self.helper.getUrl()
    }
    fn getContentLength(&self) -> Result<i64, HttpError> {
        self.helper.getContentLength()
    }
    fn openInputStream(&self) -> Result<URLInputStream, HttpError> {
        self.helper.openInputStream()
    }
    fn openInputStreamForRange(&self, start: i64, end: i64) -> Result<URLInputStream, HttpError> {
        self.helper.openInputStreamForRange(start, end)
    }
    fn exists(&self) -> Result<bool, HttpError> {
        self.helper.exists()
    }
}
