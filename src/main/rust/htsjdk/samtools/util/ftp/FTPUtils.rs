/*
 * Copyright (c) 2007-2011 by The Broad Institute of MIT and Harvard.  All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL),
 * Version 2.1 which is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR
 * WARRANTES OF ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING,
 * WITHOUT LIMITATION, WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
 * PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT OR OTHER DEFECTS, WHETHER
 * OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR RESPECTIVE
 * TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES
 * OF ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES,
 * ECONOMIC DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER
 * THE BROAD OR MIT SHALL BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT
 * SHALL KNOW OF THE POSSIBILITY OF THE FOREGOING.
 */

// Rust adaptation of HTSJDK 5.0.0, modified 2026-12-15.
//! FTP URL helpers. HTSJDK uses the unescaped path for openInputStream,
//! but sends the original path in the SIZE and seekable RETR operations.
//! Only a successful interactive login is cached. The cache is scoped by
//! host and explicit address to keep injected origins isolated.
#![allow(non_snake_case)]
use super::super::{FormatUtil, HttpError};
use super::{FTPClient, FTPEndpoint};
use crate::htsjdk::samtools::seekablestream::UserPasswordInput;
use std::{
    collections::HashMap,
    io::Read,
    net::{SocketAddr, ToSocketAddrs},
    sync::{Mutex, OnceLock},
    time::Duration,
};
type Result<T> = std::result::Result<T, HttpError>;
type Accounts = HashMap<(String, Option<SocketAddr>), String>;
fn accounts() -> &'static Mutex<Accounts> {
    static USERS: OnceLock<Mutex<Accounts>> = OnceLock::new();
    USERS.get_or_init(|| Mutex::new(HashMap::new()))
}
fn failure(message: String) -> HttpError {
    HttpError::new("htsjdk.samtools.util.RuntimeIOException", message)
}

pub struct FTPUtils;
impl FTPUtils {
    pub const TIMEOUT: i32 = 10000;
    pub(crate) fn parts(url: &str) -> Result<(&str, Option<&str>, &str)> {
        let invalid = || HttpError::new("java.net.MalformedURLException", "Invalid FTP URL");
        let (scheme, remainder) = url.split_once(':').ok_or_else(invalid)?;
        if !scheme.eq_ignore_ascii_case("ftp") {
            return Err(invalid());
        }
        let location = remainder
            .strip_prefix("//")
            .ok_or_else(invalid)?
            .split(['?', '#'])
            .next()
            .unwrap_or_default();
        let (authority, path) = location.split_at(location.find('/').unwrap_or(location.len()));
        let (user, server) = authority
            .rsplit_once('@')
            .map_or((None, authority), |(user, server)| (Some(user), server));
        let host = if let Some(ip) = server.strip_prefix('[') {
            let (host, tail) = ip.split_once(']').ok_or_else(invalid)?;
            if !tail.is_empty() && !tail.starts_with(':') {
                return Err(invalid());
            }
            host
        } else {
            server.split(':').next().ok_or_else(invalid)?
        };
        if host.is_empty() || host.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(invalid());
        }
        Ok((host, user, path))
    }
    pub(crate) fn decoded(path: &str) -> Result<String> {
        let mut bytes = Vec::with_capacity(path.len());
        let mut raw = path.bytes();
        let invalid = || HttpError::new("java.io.IOException", "Invalid FTP path");
        while let Some(b) = raw.next() {
            match b {
                b'%' => {
                    let mut part = || {
                        raw.next()
                            .and_then(|d| (d as char).to_digit(16))
                            .ok_or_else(invalid)
                    };
                    bytes.push((part()? * 16 + part()?) as u8);
                }
                0..=32 | 127 => return Err(invalid()),
                _ => bytes.push(b),
            }
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
    pub fn resourceAvailable(url: &str) -> bool {
        Self::resourceAvailableAt(url, FTPEndpoint::default())
    }
    pub fn resourceAvailableAt(url: &str, endpoint: FTPEndpoint) -> bool {
        Self::firstByte(url, endpoint).unwrap_or(false)
    }
    fn firstByte(url: &str, mut endpoint: FTPEndpoint) -> Result<bool> {
        let (host, user, path) = Self::parts(url)?;
        // URLConnection, unlike FTPClient, honors a port in the URL.
        if endpoint.address().is_none() {
            let authority = url
                .split_once("//")
                .unwrap()
                .1
                .split(['/', '?', '#'])
                .next()
                .unwrap_or_default()
                .rsplit('@')
                .next()
                .unwrap_or_default();
            if let Some((_, port)) = authority.rsplit_once(':') {
                if !port.ends_with(']') && !port.is_empty() {
                    let port = port.parse::<u16>().map_err(|_| {
                        HttpError::new("java.net.MalformedURLException", "Invalid FTP port")
                    })?;
                    let address = (host, port)
                        .to_socket_addrs()?
                        .next()
                        .ok_or_else(|| HttpError::new("java.net.UnknownHostException", host))?;
                    endpoint = FTPEndpoint::new(address);
                }
            }
        }
        let timeout = Duration::from_millis(Self::TIMEOUT as u64);
        let mut ftp = Self::connectAt(host, user, None, endpoint.withTimeout(timeout))?;
        let file = Self::decoded(path)?;
        if !ftp.pasv()?.isPositiveCompletion() {
            return Ok(false);
        }
        if ftp.retr(&file)?.getCode() >= 400 {
            return Ok(false);
        }
        match ftp.getDataStream() {
            Some(data) => Ok(data.read(&mut [0])? > 0),
            None => Ok(false),
        }
    }
    pub fn getContentLength(url: &str) -> i64 {
        Self::getContentLengthAt(url, FTPEndpoint::default())
    }
    pub fn getContentLengthAt(url: &str, endpoint: FTPEndpoint) -> i64 {
        let query = || -> Option<i32> {
            let (host, user, path) = Self::parts(url).ok()?;
            let mut ftp = Self::connectAt(host, user, None, endpoint).ok()?;
            let reply = ftp.executeCommand(&format!("size {path}")).ok()?;
            FormatUtil::new().parseInt(reply.getReplyString()?).ok()
        };
        i64::from(query().unwrap_or(-1))
    }
    pub fn connect(
        host: &str,
        user_info: Option<&str>,
        input: Option<&mut dyn UserPasswordInput>,
    ) -> Result<FTPClient> {
        Self::connectAt(host, user_info, input, FTPEndpoint::default())
    }
    pub fn connectAt(
        host: &str,
        user_info: Option<&str>,
        input: Option<&mut dyn UserPasswordInput>,
        endpoint: FTPEndpoint,
    ) -> Result<FTPClient> {
        let mut ftp = FTPClient::withEndpoint(endpoint);
        if !ftp.connect(host)?.isSuccess() {
            return Err(failure(format!("Could not connect to {host}")));
        }
        let key = (host.to_owned(), endpoint.address());
        let saved = if user_info.is_none() {
            accounts()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&key)
                .cloned()
        } else {
            None
        };
        let mut user = "anonymous";
        let mut password = "igv@broadinstitute.org";
        if let Some(info) = user_info.or(saved.as_deref()) {
            let mut fields = info.trim_end_matches(':').split(':');
            user = fields.next().unwrap_or_default();
            if let Some(p) = fields.next() {
                password = p;
            }
        }
        if !ftp.login(user, password)?.isSuccess() {
            let failed = || failure(format!("Login failure for host: {host}"));
            let input = input.ok_or_else(failed)?;
            input.setHost(host);
            loop {
                if !input.showDialog() {
                    return Err(failed());
                }
                let user = input.getUser().unwrap_or("null");
                let password = input.getPassword().unwrap_or("null");
                if ftp.login(user, password)?.isSuccess() {
                    accounts()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(key, format!("{user}:{password}"));
                    break;
                }
            }
        }
        if !ftp.binary()?.isSuccess() {
            return Err(failure(format!(
                "Could not set binary mode on host: {host}"
            )));
        }
        Ok(ftp)
    }
}
