//! Factory for an independently configured helper per URL.
#![allow(non_snake_case)]
use super::URLHelper;
use crate::htsjdk::samtools::util::HttpError;

pub trait URLHelperFactory: Send + Sync {
    fn getHelper(&self, url: &str) -> Result<Box<dyn URLHelper>, HttpError>;
}
impl<F> URLHelperFactory for F
where
    F: Fn(&str) -> Result<Box<dyn URLHelper>, HttpError> + Send + Sync,
{
    fn getHelper(&self, url: &str) -> Result<Box<dyn URLHelper>, HttpError> {
        self(url)
    }
}
