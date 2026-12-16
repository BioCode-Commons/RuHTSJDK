//! FTP URL helper with an optional explicit control address. Range requests
//! follow FTPHelper's unsupported-operation behavior.
#![allow(non_snake_case)]
use super::{URLHelper, URLInputStream};
use crate::htsjdk::samtools::util::{
    ftp::{FTPEndpoint, FTPStream, FTPUtils},
    HttpError,
};
pub struct FTPHelper {
    url: String,
    endpoint: FTPEndpoint,
}
impl FTPHelper {
    pub fn new(url: &str) -> Result<Self, HttpError> {
        Self::withEndpoint(url, FTPEndpoint::default())
    }
    pub fn withEndpoint(url: &str, endpoint: FTPEndpoint) -> Result<Self, HttpError> {
        let protocol = url
            .split_once(':')
            .map_or("", |(scheme, _)| scheme)
            .to_ascii_lowercase();
        if protocol != "ftp" {
            return Err(HttpError::new(
                "java.lang.IllegalArgumentException",
                format!("FTPHelper can only be used with ftp protocol, not {protocol}"),
            ));
        }
        FTPUtils::parts(url)?;
        Ok(Self {
            url: url.to_owned(),
            endpoint,
        })
    }
}
impl URLHelper for FTPHelper {
    fn getUrl(&self) -> &str {
        &self.url
    }
    fn getContentLength(&self) -> Result<i64, HttpError> {
        Ok(FTPUtils::getContentLengthAt(&self.url, self.endpoint))
    }
    fn openInputStream(&self) -> Result<URLInputStream, HttpError> {
        let (host, user, path) = FTPUtils::parts(&self.url)?;
        let file = FTPUtils::decoded(path)?;
        let mut ftp = FTPUtils::connectAt(host, user, None, self.endpoint)?;
        ftp.pasv()?;
        ftp.retr(&file)?;
        Ok(URLInputStream::new(FTPStream::new(ftp)))
    }
    fn openInputStreamForRange(&self, _start: i64, _end: i64) -> Result<URLInputStream, HttpError> {
        Err(HttpError::new(
            "java.lang.UnsupportedOperationException",
            "Cannot perform range operations over FTP",
        ))
    }
    fn exists(&self) -> Result<bool, HttpError> {
        Ok(FTPUtils::resourceAvailableAt(&self.url, self.endpoint))
    }
}
