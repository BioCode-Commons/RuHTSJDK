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

//! Cumulative elapsed wall time at Java currentTimeMillis resolution.
#![allow(non_snake_case)]
use std::time::{SystemTime, UNIX_EPOCH};

fn now() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_nanos().div_ceil(1_000_000) as i64),
    }
}

#[derive(Debug, Default)]
pub struct StopWatch {
    start_time: i64,
    elapsed: i64,
    running: bool,
}

impl StopWatch {
    pub fn new() -> Self {
        Self::default()
    }
    /// Starting an already running stopwatch replaces the interval start.
    pub fn start(&mut self) {
        self.start_time = now();
        self.running = true;
    }
    /// Each call adds the time since start, even if stop was already called.
    pub fn stop(&mut self) {
        self.elapsed = self
            .elapsed
            .wrapping_add(now().wrapping_sub(self.start_time));
        self.running = false;
    }
    pub fn reset(&mut self) {
        self.stop();
        self.elapsed = 0;
        self.start_time = 0;
    }
    pub fn getElapsedTime(&self) -> i64 {
        if self.running {
            self.elapsed
                .wrapping_add(now().wrapping_sub(self.start_time))
        } else {
            self.elapsed
        }
    }
    pub fn getElapsedTimeSecs(&self) -> i64 {
        self.getElapsedTime() / 1000
    }
}
