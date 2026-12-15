//! A GFF3 record and the relationships linking it to other records.
//! Relationship queries return owned handles in traversal order.
#![allow(non_snake_case)]
use super::Gff3BaseData;
use crate::htsjdk::tribble::{annotation::Strand, Feature};

pub trait Gff3Feature: Feature {
    type Related: Gff3Feature;
    fn getBaseData(&self) -> &Gff3BaseData;
    fn getSource(&self) -> &str {
        self.getBaseData().getSource()
    }
    fn getType(&self) -> &str {
        self.getBaseData().getType()
    }
    fn getStrand(&self) -> Strand {
        self.getBaseData().getStrand()
    }
    fn getPhase(&self) -> i32 {
        self.getBaseData().getPhase()
    }
    fn getScore(&self) -> f64 {
        self.getBaseData().getScore()
    }
    fn getAttributes(&self) -> &[(String, Vec<String>)] {
        self.getBaseData().getAttributes()
    }
    fn getAttribute(&self, key: &str) -> &[String] {
        self.getBaseData().getAttribute(key)
    }
    fn hasAttribute(&self, key: &str) -> bool {
        self.getBaseData().hasAttribute(key)
    }
    fn getUniqueAttribute(&self, key: &str) -> Result<Option<&str>, String> {
        self.getBaseData().getUniqueAttribute(key)
    }
    fn getID(&self) -> Option<&str> {
        self.getBaseData().getId()
    }
    fn getName(&self) -> Option<&str> {
        self.getBaseData().getName()
    }
    fn getAliases(&self) -> &[String] {
        self.getBaseData().getAliases()
    }
    fn getTopLevelFeatures(&self) -> Vec<Self::Related>;
    fn isTopLevelFeature(&self) -> bool;
    fn getParents(&self) -> Vec<Self::Related>;
    fn getChildren(&self) -> Vec<Self::Related>;
    fn getAncestors(&self) -> Vec<Self::Related>;
    fn getDescendents(&self) -> Vec<Self::Related>;
    fn getCoFeatures(&self) -> Vec<Self::Related>;
    fn flatten(&self) -> Vec<Self::Related>;
    fn hasParents(&self) -> bool;
    fn hasChildren(&self) -> bool;
    fn hasCoFeatures(&self) -> bool;
}
