//! ENA response handling with a caller-provided transport. The transport
//! receives the formatted URL and read timeout. This module opens no network
//! connections and does not configure redirects, proxies or TLS.
#![allow(non_snake_case)]
use super::GaveUpException;
use crate::htsjdk::samtools::{
    cram::io::{CramInput, InputStreamUtils},
    util::Log,
    SAMException,
};
use std::{
    io::{self, ErrorKind},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// A transport can provide a native reader with InputStreamUtils::fromReader.
/// A successful response with a missing stream differs from an empty stream.
/// The permanent-redirect diagnostic uses the original header map rendering.
pub struct EnaResponse<'a> {
    pub status: i32,
    pub input: Option<Box<dyn CramInput + 'a>>,
    pub headers: String,
}

type Transport<'a> = dyn FnMut(&str, i32) -> io::Result<EnaResponse<'a>> + 'a;

pub struct EnaRefService<'a> {
    transport: Box<Transport<'a>>,
}

fn now() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_millis() as i64,
        Err(before) => -(before.duration().as_millis() as i64),
    }
}

impl<'a> EnaRefService<'a> {
    /// Return an I/O error for a failed connection or input-stream open.
    /// Reading an opened response body has distinct, non-retryable errors.
    pub fn new(transport: impl FnMut(&str, i32) -> io::Result<EnaResponse<'a>> + 'a) -> Self {
        Self {
            transport: Box::new(transport),
        }
    }

    pub fn getSequence<'m>(
        &mut self,
        md5: impl Into<Option<&'m str>>,
    ) -> io::Result<Option<Vec<u8>>> {
        self.getSequenceWithOptions(md5, 0, 1, 0)
    }

    pub fn getSequenceWithOptions<'m>(
        &mut self,
        md5: impl Into<Option<&'m str>>,
        timeoutMs: i64,
        mut maxTries: i32,
        restBetweenTriesMs: i64,
    ) -> io::Result<Option<Vec<u8>>> {
        let md5 = md5.into().ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidInput,
                "Expecting sequence md5 but got null.",
            )
        })?;
        // The Java expression accepts all ASCII lower-case letters.
        if md5.len() != 32
            || !md5
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("Does not look like an md5 checksum: {md5}"),
            ));
        }
        let url = format!("https://www.ebi.ac.uk/ena/cram/md5/{md5}");
        let log = Log::getInstance("EnaRefService");
        let start = now();
        // The subtraction order in HTSJDK is significant, including for a
        // zero timeout. Every request makes at least one connection attempt.
        let within_time = || start.wrapping_sub(now()) < timeoutMs;
        loop {
            match (self.transport)(&url, 0) {
                Err(error) => log.error([format!("Connection attempt failed: {error}")]),
                Ok(response) => match response.status {
                    200 => {
                        let mut body = response.input.ok_or_else(|| {
                            io::Error::other(format!("Failed to download sequence for md5: {md5}"))
                        })?;
                        log.info([format!("Downloading reference sequence: {url}")]);
                        let bytes = InputStreamUtils::readFully(body.as_mut()).map_err(|e| {
                            io::Error::other(SAMException::withMessageAndCause(
                                "Exception copying stream",
                                e,
                            ))
                        });
                        if let Ok(data) = &bytes {
                            log.info([format!("Downloaded {} bases.", data.len())]);
                        }
                        if let Err(error) = body.close_input() {
                            log.error([error]);
                        }
                        return bytes.map(Some);
                    }
                    404 => return Ok(None),
                    522 | 500 => {
                        if within_time() && maxTries > 1 && restBetweenTriesMs > 0 {
                            thread::sleep(Duration::from_millis(restBetweenTriesMs as u64));
                        }
                    }
                    301 => {
                        log.error([format!(
                            "It seems that the base URL for the ENA service has changed permanently. Got error:301\n Please contact the HtsJdk developers at www.github.com/samtools/htsjdk. \nTried to access {url}\nResponse header: {}",
                            response.headers
                        )]);
                        return Err(io::Error::other("Bad http status code: 301"));
                    }
                    status => {
                        return Err(io::Error::other(format!(
                            "Unknown http status code: {status}"
                        )))
                    }
                },
            }
            if !within_time() {
                break;
            }
            maxTries = maxTries.wrapping_sub(1);
            if maxTries <= 0 {
                break;
            }
        }
        Err(io::Error::other(GaveUpException::new(md5)))
    }
}
