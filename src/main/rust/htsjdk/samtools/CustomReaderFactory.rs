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

//! Prefix-based custom reader selection. Class and archive names are opaque
//! keys for an explicitly supplied native resolver. No class loading, remote
//! access or code execution is performed by parsing the configuration.
#![allow(non_snake_case)]
use super::{Defaults, SamReader, SamReaderError};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

type OpenResult = Result<Option<Box<dyn SamReader<'static>>>, SamReaderError>;
pub trait ICustomReaderFactory: Send + Sync {
    fn open(&self, url: &str) -> OpenResult;
}
impl<F> ICustomReaderFactory for F
where
    F: Fn(&str) -> OpenResult + Send + Sync,
{
    fn open(&self, url: &str) -> OpenResult {
        self(url)
    }
}
type Resolver = Arc<dyn Fn(&str, &str) -> Option<Arc<dyn ICustomReaderFactory>> + Send + Sync>;
pub struct CustomReaderFactory {
    url_prefix: String,
    name: String,
    archive: String,
    resolver: Option<Resolver>,
    resolved: Mutex<Option<Arc<dyn ICustomReaderFactory>>>,
}
static DEFAULT_FACTORY: OnceLock<Arc<CustomReaderFactory>> = OnceLock::new();
static CURRENT_FACTORY: OnceLock<RwLock<Arc<CustomReaderFactory>>> = OnceLock::new();

impl Default for CustomReaderFactory {
    fn default() -> Self {
        Self::new(Defaults::CUSTOM_READER_FACTORY)
    }
}
impl CustomReaderFactory {
    pub fn new(config: &str) -> Self {
        let mut components = config.trim_end_matches(',').split(',');
        let prefix = components.next().unwrap_or_default();
        let class = components.next();
        Self {
            url_prefix: if class.is_some() {
                prefix.to_lowercase()
            } else {
                String::new()
            },
            name: class.unwrap_or_default().to_owned(),
            archive: components.next().unwrap_or_default().to_owned(),
            resolver: None,
            resolved: Mutex::new(None),
        }
    }
    pub fn withFactory(config: &str, factory: impl ICustomReaderFactory + 'static) -> Self {
        Self {
            resolved: Mutex::new(Some(Arc::new(factory))),
            ..Self::new(config)
        }
    }
    /// On a matching URL, resolve a configured native factory once. Failed
    /// lookups are retried on the next match, as in the upstream implementation.
    pub fn withResolver(
        config: &str,
        resolver: impl Fn(&str, &str) -> Option<Arc<dyn ICustomReaderFactory>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            resolver: Some(Arc::new(resolver)),
            ..Self::new(config)
        }
    }
    fn default_instance() -> Arc<Self> {
        DEFAULT_FACTORY
            .get_or_init(|| Arc::new(Self::default()))
            .clone()
    }
    fn current() -> &'static RwLock<Arc<Self>> {
        CURRENT_FACTORY.get_or_init(|| RwLock::new(Self::default_instance()))
    }
    pub fn setInstance(factory: impl Into<Arc<Self>>) {
        *Self::current().write().unwrap_or_else(|e| e.into_inner()) = factory.into();
    }
    pub fn getInstance() -> Arc<Self> {
        Self::current()
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn resetToDefaultInstance() {
        Self::setInstance(Self::default_instance());
    }
    pub fn maybeOpen(&self, url: &str) -> OpenResult {
        if self.url_prefix.is_empty() || !url.to_lowercase().starts_with(&self.url_prefix) {
            return Ok(None);
        }
        let factory = {
            let mut slot = self.resolved.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_none() {
                *slot = self
                    .resolver
                    .as_ref()
                    .and_then(|resolve| resolve(&self.name, &self.archive));
            }
            slot.clone()
        };
        match factory {
            Some(factory) => factory.open(url),
            None => Ok(None),
        }
    }
}
