/*
 * Copyright (c) 2007-2011 by The Broad Institute of MIT and Harvard.  All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL),
 * Version 2.1 which is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR
 * WARRANTIES OF ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING,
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
//! Streaming FTP control and passive data channels. The normal connection
//! uses port 21. Tests and applications can explicitly supply an endpoint.
//! Data sockets use the control peer's address and the PASV response port,
//! so a server cannot redirect the data connection to a different host.
#![allow(non_snake_case)]
use super::super::{FormatUtil, HttpError};
use super::FTPReply;
use std::{
    io::{BufReader, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    time::Duration,
};
type Result<T> = std::result::Result<T, HttpError>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct FTPEndpoint {
    address: Option<SocketAddr>,
    timeout: Option<Duration>,
}
impl FTPEndpoint {
    pub(crate) fn new(address: SocketAddr) -> Self {
        Self {
            address: Some(address),
            timeout: None,
        }
    }
    pub(crate) fn address(&self) -> Option<SocketAddr> {
        self.address
    }
    pub(crate) fn withTimeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
    fn socket(self, host: &str) -> Result<TcpStream> {
        let stream = match self.address {
            Some(addr) => return self.open(addr),
            None if self.timeout.is_none() => TcpStream::connect((host, 21))?,
            None => {
                let mut last = None;
                for addr in (host, 21).to_socket_addrs()? {
                    match self.open(addr) {
                        Ok(socket) => return Ok(socket),
                        Err(e) => last = Some(e),
                    }
                }
                return Err(
                    last.unwrap_or_else(|| HttpError::new("java.net.UnknownHostException", host))
                );
            }
        };
        self.configure(stream)
    }
    fn open(self, addr: SocketAddr) -> Result<TcpStream> {
        let stream = match self.timeout {
            Some(timeout) => TcpStream::connect_timeout(&addr, timeout)?,
            None => TcpStream::connect(addr)?,
        };
        self.configure(stream)
    }
    fn configure(self, stream: TcpStream) -> Result<TcpStream> {
        stream.set_read_timeout(Some(
            self.timeout
                .unwrap_or(Duration::from_millis(FTPClient::READ_TIMEOUT as u64)),
        ))?;
        Ok(stream)
    }
}
#[derive(Default)]
pub struct FTPClient {
    endpoint: FTPEndpoint,
    command: Option<BufReader<TcpStream>>,
    data: Option<TcpStream>,
    passive_port: Option<u16>,
    rest: Option<i64>,
}
impl FTPClient {
    pub const READ_TIMEOUT: i32 = 5 * 60 * 1000;
    pub fn new() -> Self {
        Self::default()
    }
    pub(crate) fn withEndpoint(endpoint: FTPEndpoint) -> Self {
        Self {
            endpoint,
            ..Self::default()
        }
    }
    pub fn connect(&mut self, host: &str) -> Result<FTPReply> {
        self.disconnect();
        self.command = Some(BufReader::new(self.endpoint.socket(host)?));
        let reply = self.getReply()?;
        if !reply.isPositiveCompletion() {
            self.disconnect();
        }
        Ok(reply)
    }
    fn control(&mut self) -> Result<&mut BufReader<TcpStream>> {
        self.command
            .as_mut()
            .ok_or_else(|| HttpError::new("java.io.IOException", "FTP client is disconnected"))
    }
    pub fn executeCommand(&mut self, command: &str) -> Result<FTPReply> {
        if command.contains(['\r', '\n', '\0']) {
            return Err(HttpError::new(
                "java.lang.IllegalArgumentException",
                "Invalid FTP command",
            ));
        }
        let stream = self.control()?.get_mut();
        // Match PrintStream.println on Unix hosts.
        let mut line = String::with_capacity(command.len() + 1);
        line.push_str(command);
        line.push('\n');
        stream.write_all(line.as_bytes())?;
        self.getReply()
    }
    pub fn login(&mut self, username: &str, password: &str) -> Result<FTPReply> {
        let response = self.executeCommand(&format!("user {username}"))?;
        if response.isPositiveIntermediate() {
            self.executeCommand(&format!("pass {password}"))
        } else {
            Ok(response)
        }
    }
    pub fn quit(&mut self) -> Result<FTPReply> {
        self.executeCommand("QUIT")
    }
    pub fn binary(&mut self) -> Result<FTPReply> {
        self.executeCommand("TYPE I")
    }
    pub fn pasv(&mut self) -> Result<FTPReply> {
        let mut reply = self.executeCommand("PASV")?;
        if matches!(reply.getCode(), 226 | 426) {
            reply = self.getReply()?;
        }
        let response = reply
            .getReplyString()
            .ok_or_else(|| HttpError::new("java.io.EOFException", "Missing FTP response"))?;
        let bad = || {
            HttpError::new(
                "java.io.IOException",
                format!("SimpleFTP received bad data link information: {response}"),
            )
        };
        let start = response.find('(').map_or(0, |i| i + 1);
        if let Some((link, _)) = response[start..].split_once(')') {
            let mut fields = link.split(',').filter(|s| !s.is_empty()).skip(4);
            let mut part = || {
                fields
                    .next()
                    .and_then(|v| FormatUtil::new().parseInt(v).ok())
                    .ok_or_else(bad)
            };
            let port = part()?.wrapping_mul(256).wrapping_add(part()?);
            self.passive_port = Some(u16::try_from(port).map_err(|_| bad())?);
        }
        if reply.isPositiveCompletion() && self.data.is_none() {
            let port = self.passive_port.ok_or_else(bad)?;
            let mut addr = self.control()?.get_ref().peer_addr()?;
            addr.set_port(port);
            self.data = Some(self.endpoint.open(addr)?);
        }
        Ok(reply)
    }
    pub fn setRestPosition(&mut self, position: i64) {
        self.rest = (position >= 0).then_some(position);
    }
    pub fn retr(&mut self, file: &str) -> Result<FTPReply> {
        if let Some(position) = self.rest {
            let rest = self.executeCommand(&format!("REST {position}"))?;
            if !rest.isSuccess() {
                return Ok(rest);
            }
        }
        self.executeCommand(&format!("RETR {file}"))
    }
    pub fn getReply(&mut self) -> Result<FTPReply> {
        FTPReply::new(self.control()?)
    }
    pub fn size(&mut self, file: &str) -> Result<FTPReply> {
        self.executeCommand(&format!("SIZE {file}"))
    }
    pub fn getDataStream(&mut self) -> Option<&mut TcpStream> {
        self.data.as_mut()
    }
    pub fn closeDataStream(&mut self) {
        self.data = None;
    }
    pub fn disconnect(&mut self) {
        self.command = None;
        self.closeDataStream();
    }
}
