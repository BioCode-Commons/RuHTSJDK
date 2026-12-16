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
//! FTP block reads open a new control connection after each completed read.
//! The original helper reports false from eof(), even after returning -1.
#![allow(non_snake_case)]
use super::super::util::{
    ftp::{FTPClient, FTPEndpoint, FTPUtils},
    FormatUtil, HttpError,
};
use super::UserPasswordInput;
use std::io::{self, Read};
type Result<T> = std::result::Result<T, HttpError>;

pub struct SeekableFTPStreamHelper {
    position: i64,
    content_length: i64,
    host: String,
    path: String,
    user: Option<String>,
    ftp: Option<FTPClient>,
    input: Option<Box<dyn UserPasswordInput + Send>>,
    endpoint: FTPEndpoint,
}
impl SeekableFTPStreamHelper {
    pub fn new(url: &str, input: Option<Box<dyn UserPasswordInput + Send>>) -> Result<Self> {
        Self::withEndpoint(url, input, FTPEndpoint::default())
    }
    pub fn withEndpoint(
        url: &str,
        input: Option<Box<dyn UserPasswordInput + Send>>,
        endpoint: FTPEndpoint,
    ) -> Result<Self> {
        let (host, user, path) = FTPUtils::parts(url)?;
        let mut helper = Self {
            position: 0,
            content_length: -1,
            host: host.into(),
            path: path.into(),
            user: user.map(str::to_owned),
            ftp: None,
            input,
            endpoint,
        };
        helper.connect()?;
        let ftp = helper.ftp.as_mut().unwrap();
        // The constructor repeats TYPE I after FTPUtils.connect.
        ftp.binary()?;
        let reply = ftp.size(path)?;
        if reply.isSuccess() {
            helper.content_length = FormatUtil::new()
                .parseLong(reply.getReplyString().unwrap_or_default())
                .map_err(|m| HttpError::new("java.lang.NumberFormatException", m))?;
        }
        Ok(helper)
    }
    fn connect(&mut self) -> Result<()> {
        if self.ftp.is_none() {
            let dialog = self
                .input
                .as_mut()
                .map(|v| v.as_mut() as &mut dyn UserPasswordInput);
            self.ftp = Some(FTPUtils::connectAt(
                &self.host,
                self.user.as_deref(),
                dialog,
                self.endpoint,
            )?);
        }
        Ok(())
    }
    pub fn seek(&mut self, position: i64) {
        self.position = position;
    }
    pub fn position(&self) -> i64 {
        self.position
    }
    pub fn eof(&self) -> bool {
        false
    }
    pub fn length(&self) -> i64 {
        self.content_length
    }
    pub fn skip(&mut self, count: i64) -> i64 {
        self.position = self.position.wrapping_add(count);
        if let Some(ftp) = self.ftp.as_mut() {
            ftp.setRestPosition(self.position);
        }
        count
    }
    pub fn readRange(&mut self, buf: &mut [u8], offset: i32, len: i32) -> Result<i32> {
        self.readNullable(Some(buf), offset, len)
    }
    pub fn readNullable(&mut self, buf: Option<&mut [u8]>, offset: i32, len: i32) -> Result<i32> {
        self.connect()?;
        // Reconnect even when validation fails. The negative argument checks
        // short-circuit before the Java code dereferences the buffer.
        if offset < 0 || len < 0 {
            return Err(HttpError::withoutMessage(
                "java.lang.IndexOutOfBoundsException",
            ));
        }
        let buffer = buf.ok_or_else(|| {
            HttpError::new(
                "java.lang.NullPointerException",
                "Cannot read the array length because \"buffer\" is null",
            )
        })?;
        let target = buffer
            .get_mut(offset as usize..)
            .and_then(|s| s.get_mut(..len as usize))
            .ok_or_else(|| HttpError::withoutMessage("java.lang.IndexOutOfBoundsException"))?;
        if len == 0 {
            return Ok(0);
        }
        // Take ownership so all exits from a nonempty read close both sockets.
        let mut ftp = self.ftp.take().unwrap();
        ftp.pasv()?;
        if self.content_length >= 0 && self.position >= self.content_length {
            return Ok(-1);
        }
        if self.position > 0 {
            ftp.setRestPosition(self.position);
        }
        ftp.retr(&self.path)?;
        let data = ftp
            .getDataStream()
            .ok_or_else(|| HttpError::new("java.io.IOException", "FTP data channel unavailable"))?;
        let mut n = 0;
        while n < target.len() {
            match data.read(&mut target[n..]) {
                Ok(0) if n == 0 => return Ok(-1),
                Ok(0) => break,
                Ok(count) => n += count,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e.into()),
            }
        }
        self.position = self.position.wrapping_add(n as i64);
        Ok(n as i32)
    }
    pub fn close(&mut self) {
        self.ftp = None;
    }
    pub fn read(&self) -> Result<i32> {
        Err(HttpError::new(
            "java.lang.UnsupportedOperationException",
            "read() is not supported on SeekableHTTPStream.  Must read in blocks.",
        ))
    }
}
