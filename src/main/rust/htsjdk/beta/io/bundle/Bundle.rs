//! Resource collection in insertion order, keyed by content type.
#![allow(non_snake_case)]
use super::{BundleResource, BundleResourceError as Error};
use std::{
    fmt,
    hash::{Hash, Hasher},
    sync::Arc,
};

pub(super) fn argument(message: impl Into<String>) -> Error {
    Error::new("java.lang.IllegalArgumentException", message)
}
pub(super) fn string_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |v, c| v.wrapping_mul(31).wrapping_add(i32::from(c)))
}
type Resource = Arc<dyn BundleResource>;

#[derive(Debug, Clone)]
pub struct Bundle {
    primary: String,
    items: Vec<Resource>,
    primary_index: usize,
}
impl Bundle {
    pub fn new(
        primary: &str,
        resources: impl IntoIterator<Item = Resource>,
    ) -> Result<Self, Error> {
        if primary.is_empty() {
            return Err(argument(
                "A non-zero length primary resource content type must be provided",
            ));
        }
        let mut items: Vec<Resource> = Vec::new();
        let mut primary_index = None;
        for resource in resources {
            let key = resource.getContentType();
            if items.iter().any(|r| r.getContentType() == key) {
                return Err(argument(format!(
                    "Attempt to add a duplicate resource for bundle key: {key}"
                )));
            }
            if key == primary {
                primary_index = Some(items.len())
            }
            items.push(resource);
        }
        if items.is_empty() {
            return Err(argument("A bundle must contain at least one resource"));
        }
        let primary_index = primary_index.ok_or_else(|| {
            argument(format!(
                "Primary resource content type {primary} is not present in the bundle's resources"
            ))
        })?;
        Ok(Self {
            primary: primary.into(),
            items,
            primary_index,
        })
    }
    pub fn get(&self, contentType: &str) -> Option<&Resource> {
        self.items
            .iter()
            .find(|r| r.getContentType() == contentType)
    }
    pub fn getOrThrow(&self, contentType: &str) -> Result<&Resource, Error> {
        self.get(contentType).ok_or_else(|| {
            argument(format!(
                "No resource found in bundle {self} with content type {contentType}"
            ))
        })
    }
    pub fn getPrimaryContentType(&self) -> &str {
        &self.primary
    }
    pub fn getPrimaryResource(&self) -> &Resource {
        &self.items[self.primary_index]
    }
    pub fn getResources(&self) -> &[Resource] {
        &self.items
    }
    pub fn iterator(&self) -> std::slice::Iter<'_, Resource> {
        self.items.iter()
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn equalsIgnoreOrder<'a>(
        first: impl Into<Option<&'a Self>>,
        second: impl Into<Option<&'a Self>>,
    ) -> bool {
        let (Some(a), Some(b)) = (first.into(), second.into()) else {
            return false;
        };
        a.primary == b.primary
            && a.items.len() == b.items.len()
            && a.items
                .iter()
                .all(|x| b.items.iter().any(|y| x.equals(y.as_ref())))
    }
    pub fn hashCode(&self) -> i32 {
        self.items
            .iter()
            .fold(0i32, |h, r| {
                h.wrapping_add(string_hash(r.getContentType()) ^ r.hashCode())
            })
            .wrapping_mul(31)
            .wrapping_add(string_hash(&self.primary))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl PartialEq for Bundle {
    fn eq(&self, other: &Self) -> bool {
        self.primary == other.primary
            && self.items.len() == other.items.len()
            && self.items.iter().all(|r| {
                other
                    .get(r.getContentType())
                    .is_some_and(|x| r.equals(x.as_ref()))
            })
    }
}
impl Eq for Bundle {}
impl Hash for Bundle {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.primary.hash(state);
        self.items.len().hash(state)
    }
}
impl fmt::Display for Bundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{} resource(s)", self.primary, self.items.len())
    }
}
impl<'a> IntoIterator for &'a Bundle {
    type Item = &'a Resource;
    type IntoIter = std::slice::Iter<'a, Resource>;
    fn into_iter(self) -> Self::IntoIter {
        self.iterator()
    }
}
