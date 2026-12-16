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
//! A data stream owning the FTP session. Close or drop to release both sockets.
#![allow(non_snake_case)]
use super::FTPClient;
use std::io::{self, Read};
pub struct FTPStream {
    ftp: FTPClient,
}
impl FTPStream {
    pub fn new(ftp: FTPClient) -> Self {
        Self { ftp }
    }
    pub fn readRange(&mut self, bytes: &mut [u8], offset: i32, len: i32) -> io::Result<i32> {
        let slice = bytes
            .get_mut(offset as usize..)
            .and_then(|b| b.get_mut(..len as usize))
            .ok_or(io::ErrorKind::InvalidInput)?;
        let n = self.read(slice)?;
        Ok(if n == 0 && len > 0 { -1 } else { n as i32 })
    }
    pub fn close(&mut self) {
        self.ftp.closeDataStream();
        self.ftp.disconnect();
    }
}
impl Read for FTPStream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.ftp
            .getDataStream()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "FTP data stream closed"))?
            .read(bytes)
    }
}
