/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Best-effort resource closing. A native close callback replaces the
//! reflective Java fallback and can adapt application-specific resources.
#![allow(non_snake_case)]
use super::{
    BinaryCodec, BlockCompressedInputStream, BlockCompressedOutputStream, BufferedLineReader,
    CloseableIterator, IntervalListWriter, Md5CalculatingInputStream, Md5CalculatingOutputStream,
};
use std::io::{self, Read, Write};

pub trait Closeable {
    fn close(&mut self) -> io::Result<()>;
}

impl<F: FnMut() -> io::Result<()>> Closeable for F {
    fn close(&mut self) -> io::Result<()> {
        self()
    }
}

macro_rules! direct {
    ($($ty:ty),*)=>{
        $(impl Closeable for $ty {
            fn close(&mut self)->io::Result<()> {Self::close(self)}
        })*
    };
}
direct!(
    BinaryCodec<'_>,
    BlockCompressedInputStream<'_>,
    BlockCompressedOutputStream<'_>,
    IntervalListWriter,
    Md5CalculatingInputStream<'_>
);

impl<W: Write> Closeable for Md5CalculatingOutputStream<W> {
    fn close(&mut self) -> io::Result<()> {
        Self::close(self)
    }
}
impl<R: Read> Closeable for BufferedLineReader<R> {
    fn close(&mut self) -> io::Result<()> {
        Self::close(self);
        Ok(())
    }
}

pub struct CloserUtil;
impl CloserUtil {
    pub fn close(resource: &mut (impl Closeable + ?Sized)) {
        let _ = resource.close();
    }
    pub fn closeNullable(resource: Option<&mut dyn Closeable>) {
        if let Some(value) = resource {
            Self::close(value);
        }
    }
    pub fn closeAll<'a>(resources: impl IntoIterator<Item = &'a mut dyn Closeable>) {
        for resource in resources {
            Self::close(resource);
        }
    }
    pub fn closeIterator(iterator: &mut (impl CloseableIterator + ?Sized)) {
        iterator.close();
    }
}
