//! htsget POST requests. Unlike GET, neither toURI nor opening the POST
//! connection validates the request. Call validateRequest explicitly.
#![allow(non_snake_case)]
use super::super::{HttpTransport, Interval, Locatable, NativeHttpTransport};
use super::{
    htsget_request::Result, htsget_response::json_text, HtsgetClass, HtsgetFormat,
    HtsgetHttpRequest, HtsgetRequest, HtsgetRequestError, HtsgetRequestField, HtsgetResponse,
    HtsgetTransport,
};
use serde_json::{Map, Value};
use std::ops::{Deref, DerefMut};

/// The base interval remains unset. POST uses a separate ordered region list.
#[derive(Debug, Clone)]
pub struct HtsgetPOSTRequest {
    base: HtsgetRequest,
    intervals: Vec<Option<Interval>>,
}
impl Deref for HtsgetPOSTRequest {
    type Target = HtsgetRequest;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl DerefMut for HtsgetPOSTRequest {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.base
    }
}
impl HtsgetPOSTRequest {
    pub fn new(endpoint: impl Into<String>) -> Result<Self> {
        Ok(Self {
            base: HtsgetRequest::new(endpoint)?,
            intervals: Vec::new(),
        })
    }
    pub fn fromRequest(request: &HtsgetRequest) -> Self {
        let mut base = request.clone();
        let intervals = base.interval.take().into_iter().map(Some).collect();
        Self { base, intervals }
    }
    pub fn setInterval(&mut self, interval: Option<&dyn Locatable>) {
        self.intervals.clear();
        self.addInterval(interval);
    }
    pub fn addInterval(&mut self, interval: Option<&dyn Locatable>) {
        self.intervals.push(interval.map(Interval::fromLocatable));
    }
    pub fn addIntervals<'a>(
        &mut self,
        intervals: impl IntoIterator<Item = Option<&'a dyn Locatable>>,
    ) {
        for i in intervals {
            self.addInterval(i);
        }
    }
    pub fn withFormat(&mut self, format: impl Into<Option<HtsgetFormat>>) -> &mut Self {
        self.setFormat(format);
        self
    }
    pub fn withDataClass(&mut self, class: impl Into<Option<HtsgetClass>>) -> &mut Self {
        self.setDataClass(class);
        self
    }
    pub fn withInterval(&mut self, interval: Option<&dyn Locatable>) -> &mut Self {
        self.addInterval(interval);
        self
    }
    pub fn withIntervals<'a>(
        &mut self,
        intervals: impl IntoIterator<Item = Option<&'a dyn Locatable>>,
    ) -> &mut Self {
        self.addIntervals(intervals);
        self
    }
    pub fn withField(&mut self, field: HtsgetRequestField) -> &mut Self {
        self.addField(field);
        self
    }
    pub fn withFields(
        &mut self,
        fields: impl IntoIterator<Item = HtsgetRequestField>,
    ) -> &mut Self {
        self.addFields(fields);
        self
    }
    pub fn withTag(&mut self, tag: impl Into<String>) -> &mut Self {
        self.addTag(tag);
        self
    }
    pub fn withTags(&mut self, tags: impl IntoIterator<Item = impl Into<String>>) -> &mut Self {
        self.addTags(tags);
        self
    }
    pub fn withNotag(&mut self, tag: impl Into<String>) -> &mut Self {
        self.addNotag(tag);
        self
    }
    pub fn withNotags(&mut self, tags: impl IntoIterator<Item = impl Into<String>>) -> &mut Self {
        self.addNotags(tags);
        self
    }
    pub fn validateRequest(&self) -> Result<()> {
        self.base.validateRequest()?;
        if self.getDataClass() == Some(HtsgetClass::header) && !self.intervals.is_empty() {
            return Err(HtsgetRequestError::Invalid(
                "Invalid request: intervals cannot be specified when class=header".into(),
            ));
        }
        Ok(())
    }
    pub fn toURI(&self) -> &str {
        self.getEndpoint()
    }
    pub fn queryBody(&self) -> Value {
        let mut body = Map::new();
        if let Some(format) = self.getFormat() {
            body.insert("format".into(), format.name().into());
        }
        if let Some(class) = self.getDataClass() {
            body.insert("class".into(), class.name().into());
        }
        if !self.getFields().is_empty() {
            body.insert(
                "fields".into(),
                Value::Array(
                    self.getFields()
                        .iter()
                        .map(|x| Value::from(x.name()))
                        .collect(),
                ),
            );
        }
        for (key, tags) in [("tags", self.getTags()), ("notags", self.getNoTags())] {
            if !tags.is_empty() {
                body.insert(
                    key.into(),
                    Value::Array(tags.iter().cloned().map(Value::String).collect()),
                );
            }
        }
        if !self.intervals.is_empty() {
            let regions = self
                .intervals
                .iter()
                .map(|entry| {
                    let mut region = Map::new();
                    if let Some(i) = entry {
                        if let Some(contig) = i.getContig() {
                            region.insert("referenceName".into(), contig.into());
                            if contig != "*" {
                                region.insert("start".into(), i.getStart().wrapping_sub(1).into());
                                if !matches!(i.getEnd(), -1 | i32::MAX) {
                                    region.insert("end".into(), i.getEnd().into());
                                }
                            }
                        }
                    }
                    Value::Object(region)
                })
                .collect();
            body.insert("regions".into(), Value::Array(regions));
        }
        Value::Object(body)
    }
    /// Preserve JSONObject's output order for the bytes sent to the transport.
    pub fn queryBodyString(&self) -> String {
        json_text(&self.queryBody())
    }
    pub fn getConnection(&self) -> HtsgetHttpRequest {
        HtsgetHttpRequest::build(
            self.getEndpoint().into(),
            Some(self.queryBodyString().into_bytes()),
        )
    }
    pub fn getResponse(
        &self,
        transport: &mut (impl HtsgetTransport + ?Sized),
    ) -> Result<HtsgetResponse> {
        self.getConnection().send(transport)
    }
    pub fn getResponseWithTransport(
        &self,
        transport: &dyn HttpTransport,
    ) -> Result<HtsgetResponse> {
        self.getConnection().sendWithTransport(transport)
    }
    pub fn getResponseNative(&self) -> Result<HtsgetResponse> {
        self.getResponseWithTransport(&NativeHttpTransport)
    }
}
