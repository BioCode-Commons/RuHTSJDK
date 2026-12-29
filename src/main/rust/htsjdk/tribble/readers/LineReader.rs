/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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
//! Tribble's line reader returns None at EOF and omits line terminators.
#![allow(non_snake_case)]

use std::io;

pub trait LineReader {
    fn readLine(&mut self) -> io::Result<Option<String>>;
    fn close(&mut self);
    /// Append the next bytes behind the last line. They come from the same requests as
    /// those of `readLine`. False stands for the end of the input.
    fn readMore(&mut self, _bytes: &mut Vec<u8>) -> io::Result<bool> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl<L: LineReader + ?Sized> LineReader for &mut L {
    fn readLine(&mut self) -> io::Result<Option<String>> {
        (**self).readLine()
    }

    fn close(&mut self) {
        (**self).close();
    }
}
