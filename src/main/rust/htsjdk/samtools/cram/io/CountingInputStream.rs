/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! Count the results returned by an HTSJDK input, including Java's differing
//! single-byte and array-read behavior at EOF.
#![allow(non_snake_case)]
use super::CramInput;
use std::io::{self, Read};

pub struct CountingInputStream<S> {
    delegate: S,
    count: i64,
}
impl<S: CramInput> CountingInputStream<S> {
    pub fn new(delegate: S) -> Self {
        Self { delegate, count: 0 }
    }

    /// Single-byte attempts increment the count before reading, even at EOF.
    pub fn read(&mut self) -> io::Result<i32> {
        self.count = self.count.wrapping_add(1);
        self.delegate.read_byte()
    }
    /// In the array overload, -1 at EOF decreases the counter by one.
    pub fn readBuffer(&mut self, data: &mut [u8]) -> io::Result<i32> {
        let n = self.delegate.read_bytes(data)?;
        self.count = self.count.wrapping_add(i64::from(n));
        Ok(n)
    }
    pub fn readRange(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        let n = self.delegate.read_range(data, offset, length)?;
        self.count = self.count.wrapping_add(i64::from(n));
        Ok(n)
    }
    pub fn skip(&mut self, length: i64) -> io::Result<i64> {
        let n = self.delegate.skip_bytes(length)?;
        self.count = self.count.wrapping_add(n);
        Ok(n)
    }
    pub fn available(&self) -> io::Result<i32> {
        self.delegate.available_bytes()
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.delegate.close_input()
    }
    pub fn mark(&mut self, limit: i32) -> io::Result<()> {
        self.delegate.mark_input(limit)
    }
    pub fn reset(&mut self) -> io::Result<()> {
        self.delegate.reset_input()?;
        self.count = 0;
        Ok(())
    }
    pub fn markSupported(&self) -> bool {
        self.delegate.mark_supported()
    }
    pub const fn getCount(&self) -> i64 {
        self.count
    }
}
impl<S: CramInput> CramInput for CountingInputStream<S> {
    fn read_byte(&mut self) -> io::Result<i32> {
        self.read()
    }
    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32> {
        self.readBuffer(data)
    }
    fn read_range(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.readRange(data, offset, length)
    }
    fn skip_bytes(&mut self, length: i64) -> io::Result<i64> {
        self.skip(length)
    }
    fn available_bytes(&self) -> io::Result<i32> {
        self.available()
    }
    fn mark_supported(&self) -> bool {
        self.markSupported()
    }
    fn mark_input(&mut self, limit: i32) -> io::Result<()> {
        self.mark(limit)
    }
    fn reset_input(&mut self) -> io::Result<()> {
        self.reset()
    }
    fn close_input(&mut self) -> io::Result<()> {
        self.close()
    }
}
impl<S: CramInput> Read for CountingInputStream<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        Ok(self.readBuffer(buffer)?.max(0) as usize)
    }
}
