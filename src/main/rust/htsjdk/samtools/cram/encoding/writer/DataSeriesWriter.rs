//! Write one CRAM data series using the encoding chosen by its descriptor.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::cram::{
    encoding::{CRAMEncoding, EncodingFactory, FactoryWriteStreams},
    structure::{DataSeriesType, EncodingDescriptor},
};
use std::{io, marker::PhantomData};

pub struct DataSeriesWriter<'a> {
    _marker: PhantomData<&'a ()>,
}
impl<'a> DataSeriesWriter<'a> {
    pub fn new<T: AsRef<[u8]>>(
        value_type: DataSeriesType,
        descriptor: &EncodingDescriptor<T>,
        streams: impl Into<Option<FactoryWriteStreams<'a>>>,
    ) -> io::Result<Self> {
        let encoding = EncodingFactory::createCRAMEncoding(value_type, descriptor)?;
        let _ = encoding.buildCodec(None, streams.into())?;
        Ok(Self {
            _marker: PhantomData,
        })
    }
}
