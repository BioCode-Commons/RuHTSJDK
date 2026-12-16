//! Unresolved reference request carrying its original MD5 key. The
//! constructor leaves the Java exception message unset.
#![allow(non_snake_case)]
use std::{error::Error, fmt};

#[derive(Clone, Debug)]
pub struct GaveUpException {
    md5: Option<String>,
}
impl GaveUpException {
    pub fn new(md5: impl Into<String>) -> Self {
        Self {
            md5: Some(md5.into()),
        }
    }
    pub fn fromNullable(md5: Option<&str>) -> Self {
        Self {
            md5: md5.map(str::to_owned),
        }
    }
    pub fn getMd5(&self) -> Option<&str> {
        self.md5.as_deref()
    }
    pub const fn getMessage(&self) -> Option<&str> {
        None
    }
    pub const fn getClassName(&self) -> &'static str {
        "htsjdk.samtools.cram.ref.GaveUpException"
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.source()
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for GaveUpException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getClassName())
    }
}
impl Error for GaveUpException {}
