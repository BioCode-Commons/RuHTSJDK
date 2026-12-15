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

//! CRAM's bit-level OutputStream overloads. Each integer supplies its low
//! `length` bits, emitted most significant first.
#![allow(non_snake_case)]
use std::io;

pub trait BitOutputStream {
    fn writeBits(&mut self, value: i32, length: i32) -> io::Result<()>;
    fn writeLongBits(&mut self, value: i64, length: i32) -> io::Result<()>;
    fn writeByteBits(&mut self, value: i8, length: i32) -> io::Result<()>;
    fn writeBit(&mut self, bit: bool) -> io::Result<()>;
    fn writeRepeatedBit(&mut self, bit: bool, repeat: i64) -> io::Result<()>;
    fn flush(&mut self) -> io::Result<()>;
    fn close(&mut self) -> io::Result<()>;
}
