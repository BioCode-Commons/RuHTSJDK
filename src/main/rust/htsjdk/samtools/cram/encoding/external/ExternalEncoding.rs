//! Shared parameters of EXTERNAL encodings. The content identifier is an
//! ITF8 field, including all 32 bits of a negative identifier.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::cram::{
    io::ITF8,
    structure::{EncodingDescriptor, EncodingID},
};
use std::fmt;

#[derive(Clone, Copy, Debug)]
pub struct ExternalEncoding {
    content_id: i32,
}
impl ExternalEncoding {
    pub const fn new(content_id: i32) -> Self {
        Self { content_id }
    }
    pub const fn id(&self) -> EncodingID {
        EncodingID::EXTERNAL
    }
    pub(crate) const fn getExternalBlockContentId(&self) -> i32 {
        self.content_id
    }
    pub fn toSerializedEncodingParams(&self) -> Vec<u8> {
        ITF8::writeUnsignedITF8Bytes(self.content_id)
    }
    pub fn toEncodingDescriptor(&self) -> EncodingDescriptor {
        EncodingDescriptor::new(self.id(), self.toSerializedEncodingParams())
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for ExternalEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Content ID: {}", self.content_id)
    }
}
