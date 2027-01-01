//! FTP URL helper with an optional explicit control address. Range requests
//! follow FTPHelper's unsupported-operation behavior.
#![allow(non_snake_case)]
use super::{URLHelper, URLInputStream};
use crate::htsjdk::samtools::util::{
    ftp::{FTPStream, FTPUtils},
    HttpError,
};
pub struct FTPHelper {
    url: String,
}
impl FTPHelper {
    pub fn new(url: &str) -> Result<Self, HttpError> {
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
        })
    }
}
impl URLHelper for FTPHelper {
    fn getUrl(&self) -> &str {
        &self.url
    }
    fn getContentLength(&self) -> Result<i64, HttpError> {
        Ok(FTPUtils::getContentLength(&self.url))
    }
    fn openInputStream(&self) -> Result<URLInputStream, HttpError> {
        let (host, user, path) = FTPUtils::parts(&self.url)?;
        let file = FTPUtils::decoded(path)?;
        let mut ftp = FTPUtils::connect(host, user, None)?;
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
        Ok(FTPUtils::resourceAvailable(&self.url))
    }
}
