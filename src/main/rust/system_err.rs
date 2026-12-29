//! `System.err` of Java.
//!
//! A `PrintStream` keeps quiet about failed writes. `eprintln!` panics instead, for
//! example if the reader of a pipe has gone, and that would end a program that
//! could still do its work. Everything that this crate prints to the standard
//! error goes through [`err_println!`](crate::err_println), [`SystemErr`] or `Log`.
use std::{
    fmt,
    io::{self, Write},
};

/// The standard error as a writer that never fails.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemErr;
impl Write for SystemErr {
    #[allow(
        clippy::disallowed_methods,
        reason = "the only place where a failed write is ignored"
    )]
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Write a text at once, so that the texts of several threads don't mix.
#[doc(hidden)]
pub fn print(text: fmt::Arguments<'_>) {
    #[cfg(test)]
    if capture::take(&text) {
        return;
    }
    let _ = SystemErr.write_all(text.to_string().as_bytes());
}

/// `System.err.print` with a format string.
#[macro_export]
macro_rules! err_print {
    ($($part:tt)*) => { $crate::system_err::print(::std::format_args!($($part)*)) };
}
/// `System.err.println` with a format string.
#[macro_export]
macro_rules! err_println {
    ($($part:tt)*) => {
        $crate::system_err::print(::std::format_args!("{}\n", ::std::format_args!($($part)*)))
    };
}

/// For tests: the texts that the calling thread prints while it runs a function.
#[cfg(test)]
pub(crate) mod capture {
    use std::{cell::RefCell, fmt};

    thread_local! {
        static TEXT: RefCell<Option<String>> = const { RefCell::new(None) };
    }
    pub(super) fn take(text: &fmt::Arguments<'_>) -> bool {
        TEXT.with_borrow_mut(|all| all.as_mut().map(|all| *all += &text.to_string()))
            .is_some()
    }
    pub(crate) fn printed<T>(run: impl FnOnce() -> T) -> (T, String) {
        let outer = TEXT.replace(Some(String::new()));
        let result = run();
        (result, TEXT.replace(outer).unwrap())
    }
}
