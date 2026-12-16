//! The builder clears its state after a successful build.
#![allow(non_snake_case)]
use super::{Bundle, BundleResource, BundleResourceError as Error};
use std::sync::Arc;

fn state(message: impl Into<String>) -> Error {
    Error::new("java.lang.IllegalStateException", message)
}
#[derive(Default, Debug)]
pub struct BundleBuilder {
    primary: Option<String>,
    items: Vec<Arc<dyn BundleResource>>,
}
impl BundleBuilder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn addPrimary(&mut self, resource: Arc<dyn BundleResource>) -> Result<&mut Self, Error> {
        let key = resource.getContentType();
        if let Some(primary) = &self.primary {
            return Err(state(format!("Can't add primary resource {key} to a bundle that already has primary resource {primary}")));
        }
        self.primary = Some(key.into());
        Ok(self.addSecondary(resource))
    }
    pub fn addSecondary(&mut self, resource: Arc<dyn BundleResource>) -> &mut Self {
        self.items.push(resource);
        self
    }
    pub fn build(&mut self) -> Result<Bundle, Error> {
        let primary = self
            .primary
            .as_deref()
            .ok_or_else(|| state("A bundle must have a primary resource."))?;
        let bundle = Bundle::new(primary, self.items.iter().cloned())?;
        self.primary = None;
        self.items.clear();
        Ok(bundle)
    }
}
