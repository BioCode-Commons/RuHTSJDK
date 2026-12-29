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

//! Level-filtered HTSJDK messages with process-wide output selection.
//! The default timestamp uses UTC. A per-logger fixed offset is available.
#![allow(non_snake_case)]

use super::{
    date_parser::date_parts,
    held_messages::{self, HeldMessage},
    java17_decimal::{doubleToString, floatToString},
    Iso8601Date,
};
use std::{
    cell::Cell,
    fmt::{self, Display, Write as _},
    io::{self, Write},
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    ERROR,
    WARNING,
    INFO,
    DEBUG,
}
impl LogLevel {
    pub const fn values() -> [Self; 4] {
        [Self::ERROR, Self::WARNING, Self::INFO, Self::DEBUG]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::ERROR => "ERROR",
            Self::WARNING => "WARNING",
            Self::INFO => "INFO",
            Self::DEBUG => "DEBUG",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|v| v.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.samtools.util.Log.LogLevel.{name}"))
    }
}
impl Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// An output destination shared by loggers. The handle can be saved and
/// restored after redirecting the global stream.
#[derive(Clone)]
pub struct LogStream(Arc<Mutex<Box<dyn Write + Send>>>);

impl LogStream {
    pub fn new(output: impl Write + Send + 'static) -> Self {
        Self(Arc::new(Mutex::new(Box::new(output))))
    }
    pub(super) fn emit(&self, message: &str) {
        let mut output = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // PrintStream records write failures internally, never propagating
        // them to the caller of a logging method.
        let _ = output.write_all(message.as_bytes());
        let _ = output.flush();
    }
}
impl Write for LogStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).flush()
    }
}

static LEVEL: AtomicU8 = AtomicU8::new(LogLevel::INFO as u8);
thread_local! {
    static SCOPED_LEVEL: Cell<Option<LogLevel>> = const { Cell::new(None) };
}
fn output() -> &'static Mutex<LogStream> {
    static OUT: OnceLock<Mutex<LogStream>> = OnceLock::new();
    OUT.get_or_init(|| Mutex::new(LogStream::new(crate::system_err::SystemErr)))
}
pub(super) fn now_millis() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(value) => value.as_millis() as i64,
        Err(error) => -(error.duration().as_millis() as i64),
    }
}

/// Java object and primitive array formatting for heterogeneous varargs.
/// Plain text calls may pass an iterator of strings directly.
#[derive(Clone, Copy)]
pub enum LogPart<'a> {
    Null,
    Text(&'a str),
    Value(&'a dyn Display),
    Booleans(&'a [bool]),
    Bytes(&'a [i8]),
    Chars(&'a [char]),
    Shorts(&'a [i16]),
    Ints(&'a [i32]),
    Longs(&'a [i64]),
    Floats(&'a [f32]),
    Doubles(&'a [f64]),
    Objects(&'a [Option<&'a dyn Display>]),
}

fn array(
    f: &mut fmt::Formatter<'_>,
    values: impl IntoIterator<Item = impl Display>,
) -> fmt::Result {
    f.write_str("[")?;
    for (i, value) in values.into_iter().enumerate() {
        if i != 0 {
            f.write_str(", ")?;
        }
        write!(f, "{value}")?;
    }
    f.write_str("]")
}
impl Display for LogPart<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Null => f.write_str("null"),
            Self::Text(s) => f.write_str(s),
            Self::Value(value) => Display::fmt(value, f),
            Self::Booleans(values) => array(f, values),
            Self::Bytes(values) => array(f, values),
            Self::Chars(values) => array(f, values),
            Self::Shorts(values) => array(f, values),
            Self::Ints(values) => array(f, values),
            Self::Longs(values) => array(f, values),
            Self::Floats(values) => array(f, values.iter().copied().map(floatToString)),
            Self::Doubles(values) => array(f, values.iter().copied().map(doubleToString)),
            Self::Objects(values) => {
                array(f, values.iter().map(|v| v.map_or(Self::Null, Self::Value)))
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Log {
    class_name: String,
    zone_minutes: Option<i32>,
}

macro_rules! level_methods {
    ($name:ident,$lazy:ident,$throwable:ident,$level:ident) => {
        pub fn $name(&self, parts: impl IntoIterator<Item = impl Display>) {
            self.emit(LogLevel::$level, None, parts);
        }
        pub fn $lazy<T: Display>(&self, supplier: impl FnOnce() -> T) {
            if Self::isEnabled(LogLevel::$level) {
                self.$name([supplier()]);
            }
        }
        /// Native callers may supply the rendered diagnostic and stack trace.
        pub fn $throwable(
            &self,
            trace: &dyn Display,
            parts: impl IntoIterator<Item = impl Display>,
        ) {
            self.emit(LogLevel::$level, Some(trace), parts);
        }
    };
}

impl Log {
    pub fn getInstance(class_name: &str) -> Self {
        let name = class_name
            .rsplit(['.', '$', ':'])
            .next()
            .unwrap_or(class_name);
        Self {
            class_name: name.to_owned(),
            zone_minutes: None,
        }
    }
    /// A fixed offset instead of the default time zone of `Iso8601Date`.
    pub fn withTimezoneOffset(mut self, minutes_east: i32) -> Self {
        self.zone_minutes = Some(minutes_east);
        self
    }
    pub fn setGlobalLogLevel(level: LogLevel) {
        LEVEL.store(level as u8, Ordering::Relaxed);
    }
    pub fn getGlobalLogLevel() -> LogLevel {
        LogLevel::values()[LEVEL.load(Ordering::Relaxed) as usize]
    }
    /// Apply a caller's verbosity for this thread without changing the process
    /// default or the verbosity of another reader running concurrently.
    pub fn withLogLevel<T>(level: LogLevel, run: impl FnOnce() -> T) -> T {
        struct Restore(Option<LogLevel>);
        impl Drop for Restore {
            fn drop(&mut self) {
                SCOPED_LEVEL.set(self.0);
            }
        }
        let _restore = Restore(SCOPED_LEVEL.replace(Some(level)));
        run()
    }
    pub fn setGlobalPrintStream(stream: LogStream) {
        let previous = {
            let mut global = output().lock().unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *global, stream)
        };
        drop(previous);
    }
    pub fn getGlobalPrintStream() -> LogStream {
        output().lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn isEnabled(level: LogLevel) -> bool {
        level <= SCOPED_LEVEL.get().unwrap_or_else(Self::getGlobalLogLevel)
    }
    pub fn getTimestamp(&self) -> String {
        let now = now_millis();
        let offset = Iso8601Date::offsetAt(self.zone_minutes, now);
        let [year, month, day, hour, minute, second, _] = date_parts(now.wrapping_add(offset));
        format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
    }
    fn emit(
        &self,
        level: LogLevel,
        trace: Option<&dyn Display>,
        parts: impl IntoIterator<Item = impl Display>,
    ) {
        if Self::isEnabled(level) {
            held_messages::log(self.format(level, trace, parts));
        }
    }
    // Equivalence: EQH-HELD-MESSAGES
    /// What the method of this level would print now, for a program that prints it later. There
    /// is no counterpart in HTSJDK.
    pub fn message(
        &self,
        level: LogLevel,
        parts: impl IntoIterator<Item = impl Display>,
    ) -> Option<HeldMessage> {
        Self::isEnabled(level).then(|| HeldMessage::new(self.format(level, None, parts)))
    }
    fn format(
        &self,
        level: LogLevel,
        trace: Option<&dyn Display>,
        parts: impl IntoIterator<Item = impl Display>,
    ) -> String {
        let mut message = format!("{level}\t{}\t{}\t", self.getTimestamp(), self.class_name);
        for part in parts {
            let _ = write!(message, "{part}");
        }
        message.push('\n');
        if let Some(trace) = trace {
            let _ = write!(message, "{trace}");
            if !message.ends_with('\n') {
                message.push('\n');
            }
        }
        message
    }
    level_methods!(error, errorLazy, errorWithThrowable, ERROR);
    level_methods!(warn, warnLazy, warnWithThrowable, WARNING);
    level_methods!(info, infoLazy, infoWithThrowable, INFO);
    level_methods!(debug, debugLazy, debugWithThrowable, DEBUG);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_levels_are_local_and_restored_on_unwind() {
        let global = Log::getGlobalLogLevel();
        Log::withLogLevel(LogLevel::ERROR, || {
            assert!(!Log::isEnabled(LogLevel::WARNING));
            assert_eq!(Log::getGlobalLogLevel(), global);
            thread_check(global);
            let result = std::panic::catch_unwind(|| {
                Log::withLogLevel(LogLevel::DEBUG, || {
                    assert!(Log::isEnabled(LogLevel::DEBUG));
                    panic!("leave scope");
                });
            });
            assert!(result.is_err());
            assert!(!Log::isEnabled(LogLevel::WARNING));
        });
        assert!(Log::isEnabled(global));
    }

    fn thread_check(global: LogLevel) {
        std::thread::spawn(move || assert!(Log::isEnabled(global)))
            .join()
            .unwrap();
    }
}
