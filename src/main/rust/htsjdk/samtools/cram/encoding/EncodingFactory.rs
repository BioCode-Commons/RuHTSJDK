/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! Runtime dispatch over the encoding IDs in the CRAM compression header.
//! FactoryEncoding records the actual result of the Java switch, including
//! the fallthrough from INT and LONG to the two byte-array encodings.
#![allow(non_snake_case)]
use super::{
    core::{experimental::*, *},
    external::*,
    ByteArrayLenEncoding, CRAMCodec, CRAMEncoding, EncodingStream,
};
use crate::htsjdk::samtools::cram::{
    io::{BitInputStream, BitOutputStream, CRAMByteReader, CRAMByteWriter},
    structure::{DataSeriesType, EncodingDescriptor, EncodingID},
};
use std::{cell::RefCell, collections::BTreeMap, fmt, io, rc::Rc};

#[derive(Default, Debug)]
pub struct EncodingFactory;
impl EncodingFactory {
    pub const fn new() -> Self {
        Self
    }
    pub fn createCRAMEncoding<T: AsRef<[u8]>>(
        value_type: DataSeriesType,
        descriptor: &EncodingDescriptor<T>,
    ) -> io::Result<FactoryEncoding> {
        Self::createCRAMEncodingFromParams(
            value_type,
            descriptor.getEncodingID(),
            descriptor.getEncodingParameters(),
        )
    }
    pub fn createCRAMEncodingFromParams(
        value_type: DataSeriesType,
        id: EncodingID,
        params: &[u8],
    ) -> io::Result<FactoryEncoding> {
        use DataSeriesType::*;
        use EncodingID::*;
        match (value_type, id) {
            (BYTE, EXTERNAL) => ExternalByteEncoding::fromSerializedEncodingParams(params)
                .map(FactoryEncoding::ExternalByte),
            (BYTE, HUFFMAN) => CanonicalHuffmanByteEncoding::fromSerializedEncodingParams(params)
                .map(FactoryEncoding::CanonicalHuffmanByte),
            (INT, HUFFMAN) => CanonicalHuffmanIntegerEncoding::fromSerializedEncodingParams(params)
                .map(FactoryEncoding::CanonicalHuffmanInteger),
            (INT, EXTERNAL) => ExternalIntegerEncoding::fromSerializedEncodingParams(params)
                .map(FactoryEncoding::ExternalInteger),
            (INT, GOLOMB) => GolombIntegerEncoding::fromSerializedEncodingParams(params)
                .map(FactoryEncoding::GolombInteger),
            (INT, GOLOMB_RICE) => GolombRiceIntegerEncoding::fromSerializedEncodingParams(params)
                .map(FactoryEncoding::GolombRiceInteger),
            (INT, BETA) => BetaIntegerEncoding::fromSerializedEncodingParams(params)
                .map(FactoryEncoding::BetaInteger),
            (INT, GAMMA) => GammaIntegerEncoding::fromSerializedEncodingParams(params)
                .map(FactoryEncoding::GammaInteger),
            (INT, SUBEXPONENTIAL) => {
                SubexponentialIntegerEncoding::fromSerializedEncodingParams(params)
                    .map(FactoryEncoding::SubexponentialInteger)
            }
            (LONG, GOLOMB) => GolombLongEncoding::fromSerializedEncodingParams(params)
                .map(FactoryEncoding::GolombLong),
            (LONG, EXTERNAL) => ExternalLongEncoding::fromSerializedEncodingParams(params)
                .map(FactoryEncoding::ExternalLong),
            (BYTE_ARRAY, EXTERNAL) => {
                ExternalByteArrayEncoding::fromSerializedEncodingParams(params)
                    .map(FactoryEncoding::ExternalByteArray)
            }
            (INT | LONG | BYTE_ARRAY, BYTE_ARRAY_STOP) => {
                ByteArrayStopEncoding::fromSerializedEncodingParams(params)
                    .map(FactoryEncoding::ByteArrayStop)
            }
            (INT | LONG | BYTE_ARRAY, BYTE_ARRAY_LEN) => {
                ByteArrayLenEncoding::fromSerializedEncodingParams(params)
                    .map(FactoryEncoding::ByteArrayLen)
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Encoding not found: value type={value_type}, encoding id={id}"),
            )),
        }
    }
}

/// The concrete encoding selected from a serialized descriptor.
#[derive(Clone, Debug)]
pub enum FactoryEncoding {
    ExternalByte(ExternalByteEncoding),
    CanonicalHuffmanByte(CanonicalHuffmanByteEncoding),
    CanonicalHuffmanInteger(CanonicalHuffmanIntegerEncoding),
    ExternalInteger(ExternalIntegerEncoding),
    GolombInteger(GolombIntegerEncoding),
    GolombRiceInteger(GolombRiceIntegerEncoding),
    BetaInteger(BetaIntegerEncoding),
    GammaInteger(GammaIntegerEncoding),
    SubexponentialInteger(SubexponentialIntegerEncoding),
    GolombLong(GolombLongEncoding),
    ExternalLong(ExternalLongEncoding),
    ExternalByteArray(ExternalByteArrayEncoding),
    ByteArrayStop(ByteArrayStopEncoding),
    ByteArrayLen(ByteArrayLenEncoding),
}
macro_rules! encodings {
    ($($name:ident => $variant:ident),+ $(,)?) => {
        $(
            impl From<$name> for FactoryEncoding {
                fn from(value: $name) -> Self {
                    Self::$variant(value)
                }
            }
        )+
        impl FactoryEncoding {
            pub const fn className(&self) -> &'static str {
                match self { $(Self::$variant(_) => stringify!($name)),+ }
            }
            pub fn toString(&self) -> String {
                self.to_string()
            }
        }
        impl fmt::Display for FactoryEncoding {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self { $(Self::$variant(e) => e.fmt(f)),+ }
            }
        }
        impl CRAMEncoding<FactoryValue> for FactoryEncoding {
            type ReadStreams<'a> = FactoryReadStreams<'a>;
            type WriteStreams<'a> = FactoryWriteStreams<'a>;
            type Codec<'a> = FactoryCodec<'a>;
            fn id(&self) -> EncodingID {
                match self { $(Self::$variant(e) => e.id()),+ }
            }
            fn stream(&self) -> EncodingStream {
                match self { $(Self::$variant(e) => e.stream()),+ }
            }
            fn toSerializedEncodingParams(&self) -> io::Result<Vec<u8>> {
                match self { $(Self::$variant(e) => e.toSerializedEncodingParams()),+ }
            }
            fn buildCodec<'a>(
                &self,
                input: Option<Self::ReadStreams<'a>>,
                output: Option<Self::WriteStreams<'a>>,
            ) -> io::Result<Self::Codec<'a>> {
                if let Self::ByteArrayLen(e) = self {
                    let codec = e.buildCodec(input, output)?;
                    return Ok(FactoryCodec(Bound::ByteArray(Box::new(codec))));
                }
                let stream = self.stream();
                let mut input = input.unwrap_or_default();
                let mut output = output.unwrap_or_default();
                input.retain(|s| s == stream);
                output.retain(|s| s == stream);
                if input.shared() || output.shared() {
                    // Validate once and emit constructor diagnostics here.
                    let huffman = match self {
                        Self::CanonicalHuffmanByte(e) if input.core.is_some() && output.core.is_none() => {
                            Some(Box::new(SharedHuffman::Byte(e.buildCodec(None, None)?)))
                        }
                        Self::CanonicalHuffmanInteger(e) if input.core.is_some() && output.core.is_none() => {
                            Some(Box::new(SharedHuffman::Integer(e.buildCodec(None, None)?)))
                        }
                        _ => {
                            self.leaf(None, None, None, None)?;
                            None
                        }
                    };
                    let shared = SharedLeaf { encoding: self.clone(), input, output, huffman };
                    return Ok(FactoryCodec(Bound::Shared(Box::new(shared))));
                }
                let (ri, re) = input.into_selected();
                let (wi, we) = output.into_selected();
                self.leaf(ri, wi, re, we)
            }
        }
    };
}
encodings! {
    ExternalByteEncoding => ExternalByte,
    CanonicalHuffmanByteEncoding => CanonicalHuffmanByte,
    CanonicalHuffmanIntegerEncoding => CanonicalHuffmanInteger,
    ExternalIntegerEncoding => ExternalInteger,
    GolombIntegerEncoding => GolombInteger,
    GolombRiceIntegerEncoding => GolombRiceInteger,
    BetaIntegerEncoding => BetaInteger,
    GammaIntegerEncoding => GammaInteger,
    SubexponentialIntegerEncoding => SubexponentialInteger,
    GolombLongEncoding => GolombLong,
    ExternalLongEncoding => ExternalLong,
    ExternalByteArrayEncoding => ExternalByteArray,
    ByteArrayStopEncoding => ByteArrayStop,
    ByteArrayLenEncoding => ByteArrayLen,
}

impl FactoryEncoding {
    pub(crate) const fn valueType(&self) -> DataSeriesType {
        match self {
            Self::ExternalByte(_) | Self::CanonicalHuffmanByte(_) => DataSeriesType::BYTE,
            Self::CanonicalHuffmanInteger(_)
            | Self::ExternalInteger(_)
            | Self::GolombInteger(_)
            | Self::GolombRiceInteger(_)
            | Self::BetaInteger(_)
            | Self::GammaInteger(_)
            | Self::SubexponentialInteger(_) => DataSeriesType::INT,
            Self::GolombLong(_) | Self::ExternalLong(_) => DataSeriesType::LONG,
            Self::ExternalByteArray(_) | Self::ByteArrayStop(_) | Self::ByteArrayLen(_) => {
                DataSeriesType::BYTE_ARRAY
            }
        }
    }
    pub(super) fn uses(&self, stream: EncodingStream) -> bool {
        match self {
            Self::ByteArrayLen(pair) => pair.uses(stream),
            _ => self.stream() == stream,
        }
    }
    fn leaf<'a>(
        &self,
        input: Option<&'a mut dyn BitInputStream>,
        output: Option<&'a mut dyn BitOutputStream>,
        reader: Option<&'a mut CRAMByteReader>,
        writer: Option<&'a mut CRAMByteWriter>,
    ) -> io::Result<FactoryCodec<'a>> {
        Ok(FactoryCodec(match self {
            Self::ExternalByte(e) => Bound::Byte(Box::new(e.buildCodec(reader, writer)?)),
            Self::CanonicalHuffmanByte(e) => Bound::Byte(Box::new(e.buildCodec(input, output)?)),
            Self::CanonicalHuffmanInteger(e) => {
                Bound::Integer(Box::new(e.buildCodec(input, output)?))
            }
            Self::ExternalInteger(e) => Bound::Integer(Box::new(e.buildCodec(reader, writer)?)),
            Self::GolombInteger(e) => Bound::Integer(Box::new(e.buildCodec(input, output)?)),
            Self::GolombRiceInteger(e) => Bound::Integer(Box::new(e.buildCodec(input, output)?)),
            Self::BetaInteger(e) => Bound::Integer(Box::new(e.buildCodec(input, output)?)),
            Self::GammaInteger(e) => Bound::Integer(Box::new(e.buildCodec(input, output)?)),
            Self::SubexponentialInteger(e) => {
                Bound::Integer(Box::new(e.buildCodec(input, output)?))
            }
            Self::GolombLong(e) => Bound::Long(Box::new(e.buildCodec(input, output)?)),
            Self::ExternalLong(e) => Bound::Long(Box::new(e.buildCodec(reader, writer)?)),
            Self::ExternalByteArray(e) => Bound::ByteArray(Box::new(e.buildCodec(reader, writer)?)),
            Self::ByteArrayStop(e) => Bound::ByteArray(Box::new(e.buildCodec(reader, writer)?)),
            Self::ByteArrayLen(_) => unreachable!("composite encodings bind each child separately"),
        }))
    }
}

/// The input or output value of a dynamically selected codec.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FactoryValue {
    Byte(i8),
    Integer(i32),
    Long(i64),
    ByteArray(Vec<u8>),
}
impl FactoryValue {
    pub(crate) const fn valueType(&self) -> DataSeriesType {
        match self {
            Self::Byte(_) => DataSeriesType::BYTE,
            Self::Integer(_) => DataSeriesType::INT,
            Self::Long(_) => DataSeriesType::LONG,
            Self::ByteArray(_) => DataSeriesType::BYTE_ARRAY,
        }
    }
}

fn cast_error(source: DataSeriesType, target: DataSeriesType) -> io::Error {
    fn name(value: DataSeriesType) -> &'static str {
        match value {
            DataSeriesType::BYTE => "java.lang.Byte",
            DataSeriesType::INT => "java.lang.Integer",
            DataSeriesType::LONG => "java.lang.Long",
            DataSeriesType::BYTE_ARRAY => "[B",
        }
    }
    let (a, b) = (name(source), name(target));
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("class {a} cannot be cast to class {b} ({a} and {b} are in module java.base of loader 'bootstrap')"),
    )
}
// A composite can use the same external block for both its lengths and
// its payload. Split the handle set by content ID, retaining a shared
// cursor only where two child encodings actually use the same stream.
type Handle<T> = Rc<RefCell<T>>;
macro_rules! streams {
    ($name:ident,$bit:ident,$bytes:ident) => {
        #[derive(Clone, Default)]
        pub struct $name<'a> {
            core: Option<Handle<&'a mut dyn $bit>>,
            external: BTreeMap<i32, Handle<&'a mut $bytes>>,
        }
        impl<'a> $name<'a> {
            pub fn new() -> Self {
                Self::default()
            }
            pub(crate) fn withCore(mut self, core: &'a mut dyn $bit) -> Self {
                self.core = Some(Rc::new(RefCell::new(core)));
                self
            }
            pub(crate) fn withExternal(mut self, id: i32, stream: &'a mut $bytes) -> Self {
                self.external.insert(id, Rc::new(RefCell::new(stream)));
                self
            }
            fn retain(&mut self, keep: impl Fn(EncodingStream) -> bool) {
                if !keep(EncodingStream::Core) {
                    self.core = None;
                }
                self.external
                    .retain(|&id, _| keep(EncodingStream::External(id)));
            }
            fn shared(&self) -> bool {
                self.core.as_ref().is_some_and(|s| Rc::strong_count(s) > 1)
                    || self.external.values().any(|s| Rc::strong_count(s) > 1)
            }
            fn into_selected(self) -> (Option<&'a mut dyn $bit>, Option<&'a mut $bytes>) {
                fn take<T>(handle: Handle<T>) -> T {
                    match Rc::try_unwrap(handle) {
                        Ok(cell) => cell.into_inner(),
                        Err(_) => unreachable!("shared streams are bound separately"),
                    }
                }
                (
                    self.core.map(take),
                    self.external.into_values().next().map(take),
                )
            }
            pub(super) fn split(
                mut self,
                lengths: &FactoryEncoding,
                bytes: &FactoryEncoding,
            ) -> (Self, Self) {
                let mut first = self.clone();
                first.retain(|stream| lengths.uses(stream));
                self.retain(|stream| bytes.uses(stream));
                (first, self)
            }
        }
    };
}
streams!(FactoryReadStreams, BitInputStream, CRAMByteReader);
streams!(FactoryWriteStreams, BitOutputStream, CRAMByteWriter);

// Keep canonical tables for the lifetime of an input data series. The
// cursor belongs to the shared bit stream, never to the cached table.
enum SharedHuffman {
    Byte(CanonicalHuffmanByteCodec<'static>),
    Integer(CanonicalHuffmanIntegerCodec<'static>),
}

struct SharedLeaf<'a> {
    huffman: Option<Box<SharedHuffman>>,
    encoding: FactoryEncoding,
    input: FactoryReadStreams<'a>,
    output: FactoryWriteStreams<'a>,
}
impl SharedLeaf<'_> {
    fn apply<T>(
        &self,
        operation: impl FnOnce(&mut FactoryCodec<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        // Child codecs keep all cursor state in their streams. A short reborrow
        // lets siblings interleave accesses to one underlying stream safely.
        fn borrow<T>(stream: &Handle<T>) -> io::Result<std::cell::RefMut<'_, T>> {
            stream
                .try_borrow_mut()
                .map_err(|e| io::Error::new(io::ErrorKind::WouldBlock, e))
        }
        let mut input = self.input.core.as_ref().map(borrow).transpose()?;
        let mut output = self.output.core.as_ref().map(borrow).transpose()?;
        let mut reader = self
            .input
            .external
            .values()
            .next()
            .map(borrow)
            .transpose()?;
        let mut writer = self
            .output
            .external
            .values()
            .next()
            .map(borrow)
            .transpose()?;
        let ri = input.as_mut().map(|s| &mut ***s as &mut dyn BitInputStream);
        let wi = output
            .as_mut()
            .map(|s| &mut ***s as &mut dyn BitOutputStream);
        let re = reader.as_mut().map(|s| &mut ***s);
        let we = writer.as_mut().map(|s| &mut ***s);
        let mut codec = ExperimentalEncoding::withWarningHandler(
            |_, _| {},
            move || self.encoding.leaf(ri, wi, re, we),
        )?;
        operation(&mut codec)
    }
}

/// A runtime codec still dispatches to the original typed bit or byte codec.
pub struct FactoryCodec<'a>(Bound<'a>);
enum Bound<'a> {
    Byte(Box<dyn CRAMCodec<i8> + 'a>),
    Integer(Box<dyn CRAMCodec<i32> + 'a>),
    Long(Box<dyn CRAMCodec<i64> + 'a>),
    ByteArray(Box<dyn CRAMCodec<Vec<u8>> + 'a>),
    Shared(Box<SharedLeaf<'a>>),
}
impl FactoryCodec<'_> {
    pub(crate) fn valueType(&self) -> DataSeriesType {
        match &self.0 {
            Bound::Byte(_) => DataSeriesType::BYTE,
            Bound::Integer(_) => DataSeriesType::INT,
            Bound::Long(_) => DataSeriesType::LONG,
            Bound::ByteArray(_) => DataSeriesType::BYTE_ARRAY,
            Bound::Shared(leaf) => leaf.encoding.valueType(),
        }
    }
    pub fn read(&mut self) -> io::Result<FactoryValue> {
        self.read_value(None)
    }
    pub fn readLength(&mut self, n: i32) -> io::Result<FactoryValue> {
        self.read_value(Some(n))
    }
    fn read_value(&mut self, length: Option<i32>) -> io::Result<FactoryValue> {
        fn read<T>(c: &mut (impl CRAMCodec<T> + ?Sized), length: Option<i32>) -> io::Result<T> {
            if let Some(n) = length {
                c.readLength(n)
            } else {
                c.read()
            }
        }
        match &mut self.0 {
            Bound::Byte(c) => read(c.as_mut(), length).map(FactoryValue::Byte),
            Bound::Integer(c) => read(c.as_mut(), length).map(FactoryValue::Integer),
            Bound::Long(c) => read(c.as_mut(), length).map(FactoryValue::Long),
            Bound::ByteArray(c) => read(c.as_mut(), length).map(FactoryValue::ByteArray),
            // External read-only leaves carry no state other than their
            // shared cursor. Borrow that cursor for one typed call, avoiding
            // a Box allocation and codec erasure for every CRAM scalar.
            Bound::Shared(leaf)
                if leaf.input.core.is_none()
                    && leaf.output.core.is_none()
                    && leaf.output.external.is_empty()
                    && !leaf.input.external.is_empty() =>
            {
                let source = leaf.input.external.values().next().unwrap();
                let mut held = source
                    .try_borrow_mut()
                    .map_err(|e| io::Error::new(io::ErrorKind::WouldBlock, e))?;
                let input = Some(&mut **held);
                match &leaf.encoding {
                    FactoryEncoding::ExternalByte(e) => {
                        read(&mut e.buildCodec(input, None)?, length).map(FactoryValue::Byte)
                    }
                    FactoryEncoding::ExternalInteger(e) => {
                        read(&mut e.buildCodec(input, None)?, length).map(FactoryValue::Integer)
                    }
                    FactoryEncoding::ExternalLong(e) => {
                        read(&mut e.buildCodec(input, None)?, length).map(FactoryValue::Long)
                    }
                    FactoryEncoding::ExternalByteArray(e) => {
                        read(&mut e.buildCodec(input, None)?, length).map(FactoryValue::ByteArray)
                    }
                    FactoryEncoding::ByteArrayStop(e) => {
                        read(&mut e.buildCodec(input, None)?, length).map(FactoryValue::ByteArray)
                    }
                    _ => {
                        drop(held);
                        leaf.apply(|c| c.read_value(length))
                    }
                }
            }

            Bound::Shared(leaf) => {
                if let (None, Some(codec), Some(source)) =
                    (length, leaf.huffman.as_deref(), leaf.input.core.as_ref())
                {
                    let mut input = source
                        .try_borrow_mut()
                        .map_err(|e| io::Error::new(io::ErrorKind::WouldBlock, e))?;
                    return match codec {
                        SharedHuffman::Byte(c) => c.read_from(&mut **input).map(FactoryValue::Byte),
                        SharedHuffman::Integer(c) => {
                            c.read_from(&mut **input).map(FactoryValue::Integer)
                        }
                    };
                }
                leaf.apply(|c| c.read_value(length))
            }
        }
    }
    pub fn write(&mut self, value: FactoryValue) -> io::Result<()> {
        let target = self.valueType();
        match (&mut self.0, value) {
            (Bound::Byte(c), FactoryValue::Byte(v)) => c.write(v),
            (Bound::Integer(c), FactoryValue::Integer(v)) => c.write(v),
            (Bound::Long(c), FactoryValue::Long(v)) => c.write(v),
            (Bound::ByteArray(c), FactoryValue::ByteArray(v)) => c.write(v),
            (Bound::Shared(leaf), v) => leaf.apply(|c| c.write(v)),
            (_, v) => Err(cast_error(v.valueType(), target)),
        }
    }
}
impl CRAMCodec<FactoryValue> for FactoryCodec<'_> {
    fn read(&mut self) -> io::Result<FactoryValue> {
        self.read()
    }
    fn readLength(&mut self, n: i32) -> io::Result<FactoryValue> {
        self.readLength(n)
    }
    fn write(&mut self, value: FactoryValue) -> io::Result<()> {
        self.write(value)
    }
}

// The length codec casts after reading. This order matters when the Java
// switch accepted a byte-array codec for an INT request by fallthrough.
macro_rules! child_codec {
    ($ty:ty,$variant:ident,$target:ident) => {
        impl CRAMCodec<$ty> for FactoryCodec<'_> {
            fn read(&mut self) -> io::Result<$ty> {
                match self.read()? {
                    FactoryValue::$variant(v) => Ok(v),
                    v => Err(cast_error(v.valueType(), DataSeriesType::$target)),
                }
            }
            fn readLength(&mut self, n: i32) -> io::Result<$ty> {
                match self.readLength(n)? {
                    FactoryValue::$variant(v) => Ok(v),
                    v => Err(cast_error(v.valueType(), DataSeriesType::$target)),
                }
            }
            fn write(&mut self, value: $ty) -> io::Result<()> {
                self.write(FactoryValue::$variant(value))
            }
        }
    };
}
child_codec!(i32, Integer, INT);
child_codec!(Vec<u8>, ByteArray, BYTE_ARRAY);
