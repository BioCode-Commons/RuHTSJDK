//! CRAM content digests. The CRC tags expose the combined checksum.
//! MessageDigestHasher retains its accumulator separately and finalizes its
//! reset digest again for each SHA tag, following HTSJDK's asByteArray.
#![allow(non_camel_case_types, non_snake_case)]
use super::{
    AbstractSerialDigest, ByteSumCombine, Crc32Hasher, IntegerSumCombine, MessageDigestHasher,
    SERIES,
};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{
    cram::structure::CRAMCompressionRecord, util::Log, SAMBinaryTagAndValue as Tag, SAMRecord,
    SAMTag, SAMTagValue,
};
use md5::Digest;
use sha1::Sha1;
use sha2::Sha512;
use std::{
    fmt::{self, Write},
    io,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KNOWN_DIGESTS {
    BD,
    SD,
    B5,
    S5,
    B1,
    S1,
}
impl KNOWN_DIGESTS {
    pub const fn values() -> &'static [Self] {
        &[Self::BD, Self::SD, Self::B5, Self::S5, Self::B1, Self::S1]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::BD => "BD",
            Self::SD => "SD",
            Self::B5 => "B5",
            Self::S5 => "S5",
            Self::B1 => "B1",
            Self::S1 => "S1",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values().iter().copied().find(|kind|kind.name()==name)
        .ok_or_else(||format!("No enum constant htsjdk.samtools.cram.digest.ContentDigests.KNOWN_DIGESTS.{name}"))
    }
    pub fn valueOfNullable(name: Option<&str>) -> Result<Self, String> {
        Self::valueOf(name.ok_or("Name is null")?)
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn compareTo(self, other: &Self) -> i32 {
        self.ordinal() - other.ordinal()
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
    fn createDigester(self) -> Digester {
        let series = match self {
            Self::BD | Self::B5 | Self::B1 => SERIES::BASES,
            _ => SERIES::SCORES,
        };
        let hash = match self {
            Self::BD | Self::SD => Hash::Crc(Crc32Hasher::new(IntegerSumCombine)),
            Self::B5 | Self::S5 => Hash::Message(Box::new(MessageDigestHasher::new(
                Sha512::new(),
                ByteSumCombine,
                None,
            ))),
            Self::B1 | Self::S1 => Hash::Message(Box::new(MessageDigestHasher::new(
                Sha1::new(),
                ByteSumCombine,
                None,
            ))),
        };
        Digester {
            kind: self,
            code: SAMTag::makeBinaryTag(self.name()).expect("two-letter content digest tag"),
            series,
            hash,
        }
    }
}
impl fmt::Display for KNOWN_DIGESTS {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
enum Hash {
    Crc(Crc32Hasher),
    Message(Box<dyn AbstractSerialDigest<Vec<u8>>>),
}
struct Digester {
    kind: KNOWN_DIGESTS,
    code: i16,
    series: SERIES,
    hash: Hash,
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
impl Digester {
    fn add(&mut self, bytes: Option<&[u8]>) -> io::Result<()> {
        match &mut self.hash {
            Hash::Crc(digest) => digest.add(bytes.ok_or_else(|| {
                thrown::null_pointer(
                    io::ErrorKind::InvalidInput,
                    "Cannot read the array length because \"b\" is null",
                )
            })?),
            Hash::Message(digest) => digest.add(bytes.ok_or_else(|| {
                thrown::null_pointer(
                    io::ErrorKind::InvalidInput,
                    "Cannot read the array length because \"input\" is null",
                )
            })?),
        }
    }
    fn bytes(&mut self) -> io::Result<Vec<u8>> {
        match &mut self.hash {
            Hash::Crc(digest) => digest.asByteArray(),
            Hash::Message(digest) => digest.asByteArray(),
        }
    }
}
pub struct ContentDigests {
    digesters: Vec<Digester>,
}
impl ContentDigests {
    pub const ALL: &'static [KNOWN_DIGESTS] = KNOWN_DIGESTS::values();
    pub const CRC32: &'static [KNOWN_DIGESTS] = &[KNOWN_DIGESTS::BD, KNOWN_DIGESTS::SD];

    /// EnumSet iteration removes duplicates and follows declaration order.
    pub fn create(requested: impl AsRef<[KNOWN_DIGESTS]>) -> Self {
        let requested = requested.as_ref();
        Self {
            digesters: Self::ALL
                .iter()
                .copied()
                .filter(|d| requested.contains(d))
                .map(KNOWN_DIGESTS::createDigester)
                .collect(),
        }
    }
    /// This overload follows the actual linked-list order and ignores
    /// unrecognized tags, independently of their value types.
    pub fn createFromTags<'a>(tags: impl Into<Option<&'a Tag>>) -> io::Result<Self> {
        let mut digesters = Vec::new();
        if let Some(tag) = tags.into() {
            for node in tag.iter() {
                let name = SAMTag::makeStringTag(node.tag()).map_err(invalid)?;
                if let Ok(kind) = KNOWN_DIGESTS::valueOf(name) {
                    digesters.push(kind.createDigester());
                }
            }
        }
        Ok(Self { digesters })
    }
    pub fn addSAMRecord(&mut self, record: &SAMRecord) -> io::Result<()> {
        for digest in &mut self.digesters {
            digest.add(digest.series.getBytes(record))?;
        }
        Ok(())
    }
    pub fn add(&mut self, record: &CRAMCompressionRecord) -> io::Result<()> {
        for digest in &mut self.digesters {
            digest.add(Some(digest.series.getCRAMBytes(record)))?;
        }
        Ok(())
    }
    pub fn getAsTags(&mut self) -> io::Result<Option<Tag>> {
        let mut result: Option<Tag> = None;
        for digest in &mut self.digesters {
            let node = Tag::new(digest.code, digest.bytes()?).map_err(invalid)?;
            if let Some(first) = result.as_mut() {
                first.insert(node).map_err(invalid)?;
            } else {
                result = Some(node);
            }
        }
        Ok(result)
    }
    pub fn test<'a>(&mut self, tags: impl Into<Option<&'a Tag>>) -> io::Result<bool> {
        let tags = tags.into();
        let log = Log::getInstance("htsjdk.samtools.cram.digest.ContentDigests");
        for digest in &mut self.digesters {
            let tags=tags.ok_or_else(||thrown::null_pointer(io::ErrorKind::InvalidInput, "Cannot invoke \"htsjdk.samtools.SAMBinaryTagAndValue.find(short)\" because \"tags\" is null"))?;
            let Some(node) = tags.find(digest.code) else {
                continue;
            };
            let SAMTagValue::ByteArray(expected) = node.value() else {
                return Err(thrown::runtime(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "Expecting a byte array but got: {}",
                        node.value().className()
                    ),
                ));
            };
            let expected = expected.toVec();
            let actual = digest.bytes()?;
            if expected != actual {
                log.error([format!(
                    "Content hash mismatch for tag {}, actual: {}; expected: {}",
                    digest.kind,
                    hex(&actual),
                    hex(&expected)
                )]);
                return Ok(false);
            }
            log.debugLazy(|| format!("Content digest ok: {}", digest.kind));
        }
        Ok(true)
    }
}
fn hex(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(encoded, "{b:02X}");
    }
    encoded
}
