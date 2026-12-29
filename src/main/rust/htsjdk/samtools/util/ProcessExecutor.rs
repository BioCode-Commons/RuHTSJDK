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

//! Local process execution matching the output contracts of HTSJDK 5.0.0.
//!
//! Commands are executed directly. A string is tokenized on Java's five
//! default whitespace delimiters. Quotes and shell operators are literal.
//! Prefer the parts overloads to preserve spaces within arguments. Only run
//! trusted commands. Output is read as UTF-8 with replacement for bad bytes.
//! Both pipes are drained concurrently to avoid blocking on a full pipe.
#![allow(non_snake_case)]
use super::super::SAMException;
use super::Log;
use std::{
    borrow::Cow,
    fmt,
    io::{self, Read, Write},
    process::{Command, ExitStatus, Stdio},
    thread,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExitStatusAndOutput {
    pub exitStatus: i32,
    pub stdout: String,
    pub stderr: Option<String>,
}
impl ExitStatusAndOutput {
    pub fn new(exitStatus: i32, stdout: impl Into<String>, stderr: Option<String>) -> Self {
        Self {
            exitStatus,
            stdout: stdout.into(),
            stderr,
        }
    }
}

/// The cause of an execution failure is available via SAMException::getCause.
#[derive(Debug)]
pub struct ProcessFailure {
    class: &'static str,
    message: String,
    source: Option<io::Error>,
}
impl ProcessFailure {
    fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
            source: None,
        }
    }
    fn launch(command: &str, error: io::Error) -> Self {
        let reason = match error.kind() {
            io::ErrorKind::NotFound => "No such file or directory".to_owned(),
            io::ErrorKind::PermissionDenied => "Permission denied".to_owned(),
            io::ErrorKind::NotADirectory => "Not a directory".to_owned(),
            _ => error.to_string(),
        };
        let reason = match error.raw_os_error() {
            Some(errno) => format!("error={errno}, {reason}"),
            None => reason,
        };
        Self {
            class: "java.io.IOException",
            message: format!("Cannot run program \"{command}\": {reason}"),
            source: Some(error),
        }
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> &str {
        &self.message
    }
}
impl fmt::Display for ProcessFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ProcessFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_ref().map(|e| e as &dyn std::error::Error)
    }
}
impl From<io::Error> for ProcessFailure {
    fn from(e: io::Error) -> Self {
        Self {
            class: "java.io.IOException",
            message: e.to_string(),
            source: Some(e),
        }
    }
}
type Result<T> = std::result::Result<T, SAMException>;
type ChildResult<T> = std::result::Result<T, ProcessFailure>;

#[derive(Clone, Copy)]
enum Mode {
    Log,
    Capture,
    Interleaved,
}
fn tokens(command: &str) -> Vec<&str> {
    command
        .split([' ', '\t', '\r', '\n', '\u{000c}'])
        .filter(|s| !s.is_empty())
        .collect()
}
fn exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        128 + status.signal().unwrap_or(0)
    }
    #[cfg(not(unix))]
    {
        -1
    }
}
fn drain(mut stream: impl Read, mode: Mode, error: bool) -> io::Result<String> {
    let mut out = String::new();
    let log = Log::getInstance("ProcessExecutor");
    let mut emit = |bytes: &[u8]| {
        // InputStreamReader replaces an encoded UTF-16 surrogate once.
        // Borrow valid lines and use the shared Java decoder on malformed text.
        let line = match std::str::from_utf8(bytes) {
            Ok(text) => Cow::Borrowed(text),
            Err(_) => Cow::Owned(super::decode_utf8(bytes.to_vec())),
        };
        match mode {
            Mode::Log if error => log.error([line]),
            Mode::Log => log.info([line]),
            _ => {
                out.push_str(&line);
                out.push('\n');
            }
        }
    };
    // BufferedReader.readLine recognizes CR, LF and CRLF, including a
    // terminator split across two reads. The returned text always uses LF.
    let mut block = [0u8; 8192];
    let mut pending = Vec::new();
    let mut cr = false;
    loop {
        let n = match stream.read(&mut block) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let mut start = 0;
        for (i, &b) in block[..n].iter().enumerate() {
            if b == b'\r' || b == b'\n' {
                if !(cr && b == b'\n') {
                    pending.extend_from_slice(&block[start..i]);
                    emit(&pending);
                    pending.clear();
                }
                start = i + 1;
            }
            cr = b == b'\r';
        }
        pending.extend_from_slice(&block[start..n]);
    }
    if !pending.is_empty() {
        emit(&pending);
    }
    Ok(out)
}
fn run(parts: &[&str], input: Option<&str>, mode: Mode) -> ChildResult<ExitStatusAndOutput> {
    let (program, args) = parts.split_first().ok_or_else(|| {
        ProcessFailure::new(
            "java.lang.ArrayIndexOutOfBoundsException",
            "Index 0 out of bounds for length 0",
        )
    })?;
    if parts.iter().any(|s| s.contains('\0')) {
        return Err(ProcessFailure::new(
            "java.io.IOException",
            "invalid null character in command",
        ));
    }
    let mut child = Command::new(program)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| ProcessFailure::launch(program, e))?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().expect("piped standard output");
    let stderr = child.stderr.take().expect("piped standard error");
    let output = thread::scope(|scope| -> io::Result<(String, String)> {
        let errors = thread::Builder::new()
            .name("ProcessExecutor Thread".into())
            .spawn_scoped(scope, move || drain(stderr, mode, true))?;
        let write = if let (Some(mut sink), Some(data)) = (stdin, input) {
            Some(
                thread::Builder::new()
                    .name("ProcessExecutor Input".into())
                    .spawn_scoped(scope, move || -> io::Result<()> {
                        sink.write_all(data.as_bytes())?;
                        sink.write_all(if cfg!(windows) { b"\r\n" } else { b"\n" })
                    })?,
            )
        } else {
            None
        };
        let stdout = drain(stdout, mode, false);
        let stderr = errors
            .join()
            .map_err(|_| io::Error::other("Process error reader panicked"))?;
        if let Some(write) = write {
            write
                .join()
                .map_err(|_| io::Error::other("Process input writer panicked"))??;
        }
        Ok((stdout?, stderr?))
    });
    if output.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let (stdout, mut stderr) = output?;
    let status = exit_code(status);
    Ok(match mode {
        // The Java readLine loop uses a short-circuit OR. It consumes all
        // stderr lines before the first stdout line, even when both are ready.
        Mode::Interleaved => {
            stderr.push_str(&stdout);
            ExitStatusAndOutput::new(status, stderr, None)
        }
        _ => ExitStatusAndOutput::new(status, stdout, Some(stderr)),
    })
}
fn wrap(label: &str, failure: ProcessFailure) -> SAMException {
    SAMException::withMessageAndCause(format!("Unexpected exception executing [{label}]"), failure)
}
fn command(value: &str, mode: Mode) -> Result<ExitStatusAndOutput> {
    if value.is_empty() {
        return Err(wrap(
            value,
            ProcessFailure::new("java.lang.IllegalArgumentException", "Empty command"),
        ));
    }
    run(&tokens(value), None, mode).map_err(|e| wrap(value, e))
}
fn parts<S: AsRef<str>>(
    parts: &[S],
    input: Option<&str>,
    mode: Mode,
) -> Result<ExitStatusAndOutput> {
    let names: Vec<_> = parts.iter().map(AsRef::as_ref).collect();
    run(&names, input, mode).map_err(|e| wrap(&names.join(" "), e))
}

pub struct ProcessExecutor;
impl ProcessExecutor {
    pub fn execute(value: &str) -> Result<i32> {
        Ok(command(value, Mode::Log)?.exitStatus)
    }
    pub fn executeParts<S: AsRef<str>>(values: &[S]) -> Result<i32> {
        Self::executeWithInput(values, None)
    }
    /// When supplied, append one line terminator to the string and close
    /// stdin. With no input the child receives EOF immediately.
    pub fn executeWithInput<S: AsRef<str>>(values: &[S], input: Option<&str>) -> Result<i32> {
        Ok(parts(values, input, Mode::Log)?.exitStatus)
    }
    pub fn executeAndReturnResult(value: &str) -> Result<String> {
        let result = command(value, Mode::Capture)?;
        Ok(if result.exitStatus == 0 {
            result.stdout
        } else {
            result.stderr.unwrap_or_default()
        })
    }
    pub fn executeAndReturnInterleavedOutput(value: &str) -> Result<ExitStatusAndOutput> {
        command(value, Mode::Interleaved)
    }
    pub fn executeAndReturnInterleavedOutputParts<S: AsRef<str>>(
        values: &[S],
    ) -> Result<ExitStatusAndOutput> {
        parts(values, None, Mode::Interleaved)
    }
}
