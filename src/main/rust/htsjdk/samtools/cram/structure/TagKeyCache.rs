//! Cache metadata for unique packed three-byte tag identifiers in dictionary order.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::SAMTag;

#[derive(Clone, Debug)]
pub struct TagKeyInfo {
    pub key: String,
    pub keyType3Bytes: String,
    pub keyType3BytesAsInt: i32,
    pub code: i16,
    pub r#type: char,
}

impl TagKeyInfo {
    fn new(id: i32) -> Result<Self, String> {
        let [_, first, second, kind] = id.to_be_bytes();
        let key = String::from_iter([char::from(first), char::from(second)]);
        let code = SAMTag::makeBinaryTag(&key)?;
        let r#type = char::from(kind);
        Ok(Self {
            keyType3Bytes: format!("{key}{}", r#type),
            key,
            keyType3BytesAsInt: id,
            code,
            r#type,
        })
    }
}

#[derive(Debug)]
pub struct TagKeyCache {
    ids: Vec<i32>,
    infos: Vec<TagKeyInfo>,
}

impl TagKeyCache {
    /// Each dictionary row contains a series of three-byte tag identifiers.
    /// Longer inputs are interpreted using just the first three bytes.
    pub fn new<T: AsRef<[u8]>>(dictionary: &[impl AsRef<[T]>]) -> Result<Self, String> {
        let capacity = dictionary.iter().map(|row| row.as_ref().len()).sum();
        let mut ids = Vec::with_capacity(capacity);
        let mut infos = Vec::with_capacity(capacity);
        for row in dictionary {
            for tag in row.as_ref() {
                let bytes = tag.as_ref();
                let [a, b, c, ..] = bytes else {
                    let n = bytes.len();
                    return Err(format!("Index {n} out of bounds for length {n}"));
                };
                // ReadTag.name3BytesToInt packs the tag and type big-endian.
                let id = i32::from_be_bytes([0, *a, *b, *c]);
                if !ids.contains(&id) {
                    ids.push(id);
                    infos.push(TagKeyInfo::new(id)?);
                }
            }
        }
        Ok(Self { ids, infos })
    }
    pub fn get(&self, id: i32) -> Option<&TagKeyInfo> {
        self.ids
            .iter()
            .position(|&key| key == id)
            .map(|i| &self.infos[i])
    }
}
