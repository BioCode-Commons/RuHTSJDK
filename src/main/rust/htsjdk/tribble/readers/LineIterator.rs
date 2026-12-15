//! Fallible iteration over lines. The borrowed peek does not advance the reader.
#![allow(non_snake_case)]

use std::io;

pub trait LineIterator: Iterator<Item = io::Result<String>> {
    fn hasNext(&mut self) -> io::Result<bool>;
    fn peek(&self) -> io::Result<Option<&str>>;
    fn nextLine(&mut self) -> io::Result<String>;

    fn remove(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Remove() not supported.",
        ))
    }
}
