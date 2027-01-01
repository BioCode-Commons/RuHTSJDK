/*
 * Copyright (c) 2007-2010 by The Broad Institute, Inc. and the Massachusetts Institute of Technology.
 * All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL), Version 2.1 which
 * is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR WARRANTIES OF
 * ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING, WITHOUT LIMITATION, WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT
 * OR OTHER DEFECTS, WHETHER OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR
 * RESPECTIVE TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES OF
 * ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES, ECONOMIC
 * DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER THE BROAD OR MIT SHALL
 * BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT SHALL KNOW OF THE POSSIBILITY OF THE
 * FOREGOING.
 */

//! Local feature reader selection and the shared behavior of indexed readers.
//! The reader and its header are typed by the supplied codec. Tabix decoding
//! requires an ASCII codec. Binary codecs use the separate binary overload.
#![allow(non_snake_case)]

use super::{
    index::Index, util::ParsingUtils, AsciiFeatureCodec, BinaryFeatureCodec, Feature, FeatureCodec,
    FeatureReader, TabixFeatureReader, TribbleException, TribbleIndexedFeatureReader,
};
use crate::htsjdk::samtools::util::{
    CloseableIterator, FileExtensions, IteratorError, Locatable, RuntimeIOException,
};
use std::{
    fs::File,
    io,
    marker::PhantomData,
    path::Path,
    sync::{Arc, RwLock},
};

/// The injectable Tabix detector used by the factory. Passing None to
/// setComponentMethods restores the built-in detector.
pub trait ComponentMethods: Send + Sync {
    fn isTabix(&self, resource_path: &str, index_path: Option<&str>) -> io::Result<bool> {
        AbstractFeatureReader::isTabix(resource_path, index_path)
    }
}

static METHODS: RwLock<Option<Arc<dyn ComponentMethods>>> = RwLock::new(None);

pub struct AbstractFeatureReader;

type Reader<'a, C> = Box<
    dyn FeatureReader<Record = <C as FeatureCodec>::Record, Header = <C as FeatureCodec>::Header>
        + 'a,
>;

impl AbstractFeatureReader {
    pub const BLOCK_COMPRESSED_EXTENSIONS: &'static [&'static str] =
        FileExtensions::BLOCK_COMPRESSED;

    pub fn setComponentMethods(methods: Option<Arc<dyn ComponentMethods>>) {
        *METHODS.write().unwrap_or_else(|e| e.into_inner()) = methods;
    }

    pub fn hasBlockCompressedExtension(name: &str) -> bool {
        let name = if name.starts_with("http://") || name.starts_with("https://") {
            name.split('?').next().unwrap_or_default()
        } else {
            name
        };
        let lower = name.to_ascii_lowercase();
        FileExtensions::BLOCK_COMPRESSED
            .iter()
            .any(|suffix| lower.ends_with(*suffix))
    }

    pub fn hasBlockCompressedFileExtension(file: impl AsRef<Path>) -> bool {
        file.as_ref()
            .file_name()
            .is_some_and(|name| Self::hasBlockCompressedExtension(&name.to_string_lossy()))
    }

    /// The URI overload checks the path, ignoring query and fragment.
    pub fn hasBlockCompressedUriExtension(uri: &str) -> bool {
        let value = uri.split(['?', '#']).next().unwrap_or_default();
        let path = if let Some((_, rest)) = value.split_once("://") {
            rest.split_once('/').map_or("", |(_, p)| p)
        } else {
            value
        };
        Self::hasBlockCompressedExtension(path)
    }

    pub fn isTabix(resource_path: &str, index_path: Option<&str>) -> io::Result<bool> {
        if !Self::hasBlockCompressedExtension(resource_path) {
            return Ok(false);
        }
        let default;
        let index = match index_path {
            Some(p) => p,
            None => {
                default = ParsingUtils::appendToPath(resource_path, FileExtensions::TABIX_INDEX);
                &default
            }
        };
        ParsingUtils::resourceExists(index)
    }

    fn detect<C: FeatureCodec>(resource: &str, index: Option<&str>, codec: &C) -> io::Result<bool> {
        let path = codec
            .getPathToDataFile(resource)
            .map_err(io::Error::other)?;
        let detector = METHODS.read().unwrap_or_else(|e| e.into_inner()).clone();
        match detector {
            Some(methods) => methods.isTabix(&path, index),
            None => Self::isTabix(&path, index),
        }
    }

    pub fn getFeatureReader<'a, C: AsciiFeatureCodec + 'a>(
        resource: &str,
        codec: C,
    ) -> io::Result<Reader<'a, C>> {
        Self::getFeatureReaderWithOptions(resource, None, codec, true)
    }

    pub fn getFeatureReaderWithRequirement<'a, C: AsciiFeatureCodec + 'a>(
        resource: &str,
        codec: C,
        require_index: bool,
    ) -> io::Result<Reader<'a, C>> {
        Self::getFeatureReaderWithOptions(resource, None, codec, require_index)
    }

    pub fn getFeatureReaderWithOptions<'a, C: AsciiFeatureCodec + 'a>(
        resource: &str,
        index: Option<&str>,
        codec: C,
        require_index: bool,
    ) -> io::Result<Reader<'a, C>> {
        Self::getFeatureReaderWithWrappers(resource, index, codec, require_index, None, None)
    }

    /// Local files bypass provider-specific channel wrappers.
    pub fn getFeatureReaderWithWrappers<'a, C: AsciiFeatureCodec + 'a>(
        resource: &str,
        index: Option<&str>,
        codec: C,
        require_index: bool,
        wrapper: Option<fn(File) -> File>,
        index_wrapper: Option<fn(File) -> File>,
    ) -> io::Result<Reader<'a, C>> {
        Self::openWithTarget(resource, index, codec, require_index, wrapper, index_wrapper, None)
    }

    pub(crate) fn openWithTarget<'a, C: AsciiFeatureCodec + 'a>(
        resource: &str,
        index: Option<&str>,
        codec: C,
        require_index: bool,
        wrapper: Option<fn(File) -> File>,
        index_wrapper: Option<fn(File) -> File>,
        target: Option<&str>,
    ) -> io::Result<Reader<'a, C>> {
        let open = || -> io::Result<Reader<'a, C>> {
            if Self::detect(resource, index, &codec)? {
                Ok(Box::new(TabixFeatureReader::withTarget(
                    resource,
                    index,
                    codec,
                    wrapper,
                    index_wrapper,
                    target,
                )?))
            } else {
                Ok(Box::new(TribbleIndexedFeatureReader::withWrappers(
                    resource,
                    index,
                    codec,
                    require_index,
                    wrapper,
                    index_wrapper,
                )?))
            }
        };
        open().map_err(|e| Self::factoryError(e, resource))
    }

    /// The non-ASCII branch rejects a Tabix resource before opening the data.
    pub fn getBinaryFeatureReader<C: BinaryFeatureCodec>(
        resource: &str,
        index: Option<&str>,
        codec: C,
        require_index: bool,
    ) -> io::Result<TribbleIndexedFeatureReader<C>> {
        let open = || {
            if Self::detect(resource, index, &codec)? {
                let name = std::any::type_name::<C>()
                    .rsplit("::")
                    .next()
                    .unwrap_or_default();
                return Err(io::Error::other(TribbleException::new(format!(
                    "Tabix indexed files only work with ASCII codecs, but received non-Ascii codec {name}"
                ))));
            }
            TribbleIndexedFeatureReader::withIndexFile(resource, index, codec, require_index)
        };
        open().map_err(|e| Self::factoryError(e, resource))
    }

    /// Supplied indexes take precedence over file extension detection.
    pub fn getFeatureReaderWithIndex<C: FeatureCodec, I: Index + 'static>(
        resource: &str,
        codec: C,
        index: I,
    ) -> io::Result<TribbleIndexedFeatureReader<C>> {
        TribbleIndexedFeatureReader::withIndex(resource, codec, index).map_err(|e| {
            if e.get_ref().is_some_and(|p| p.is::<TribbleException>()) {
                e
            } else {
                io::Error::other(TribbleException::malformedFeatureFileWithCause(
                    "Unable to create AbstractFeatureReader using feature file ",
                    resource,
                    e,
                ))
            }
        })
    }

    fn factoryError(mut error: io::Error, resource: &str) -> io::Error {
        if let Some(e) = error
            .get_mut()
            .and_then(|p| p.downcast_mut::<TribbleException>())
        {
            e.setSource(Some(resource));
            error
        } else {
            io::Error::other(TribbleException::malformedFeatureFileWithCause(
                "Unable to create BasicFeatureReader using feature file ",
                resource,
                error,
            ))
        }
    }

    pub(super) fn headerError(path: &str, error: io::Error) -> io::Error {
        io::Error::other(TribbleException::malformedFeatureFileWithCause(
            format!("Unable to parse header with error: {error}"),
            path,
            error,
        ))
    }

    pub(super) fn decodeError(
        path: &str,
        mut error: io::Error,
        number_message: impl FnOnce() -> String,
    ) -> io::Error {
        if let Some(e) = error
            .get_mut()
            .and_then(|p| p.downcast_mut::<TribbleException>())
        {
            e.setSource(Some(path));
        } else if error.get_ref().is_some_and(|e| {
            e.is::<std::num::ParseIntError>() || e.is::<std::num::ParseFloatError>()
        }) || error.to_string().starts_with("For input string:")
        {
            return io::Error::other(TribbleException::malformedFeatureFileWithCause(
                number_message(),
                path,
                error,
            ));
        }
        error
    }

    pub(super) fn nextError(last: &dyn Locatable, error: io::Error) -> io::Error {
        if error
            .get_ref()
            .is_some_and(|p| p.is::<TribbleException>() || p.is::<RuntimeIOException>())
        {
            return error;
        }
        let message = format!(
            "Unable to read the next record, the last record was at {}:{}-{}",
            last.getContig().unwrap_or("null"),
            last.getStart(),
            last.getEnd()
        );
        io::Error::new(
            error.kind(),
            RuntimeIOException::withMessageAndCause(message, error),
        )
    }
}

/// Returned when an index contains no entry for the requested contig.
pub struct EmptyIterator<T: Feature>(PhantomData<fn() -> T>);

impl<T: Feature> EmptyIterator<T> {
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}
impl<T: Feature> Default for EmptyIterator<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T: Feature> Iterator for EmptyIterator<T> {
    type Item = io::Result<T>;
    fn next(&mut self) -> Option<Self::Item> {
        None
    }
}
impl<T: Feature> CloseableIterator for EmptyIterator<T> {
    fn hasNext(&mut self) -> bool {
        false
    }
    fn close(&mut self) {}
    fn remove(&mut self) -> Result<(), IteratorError> {
        Ok(())
    }
}
