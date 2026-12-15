//! Interface for codecs that implement a version upgrade.
#![allow(non_snake_case)]

use super::HtsVersion;

pub trait Upgradeable {
    fn runVersionUpgrade(&mut self, source: &HtsVersion, target: &HtsVersion) -> bool;
}
