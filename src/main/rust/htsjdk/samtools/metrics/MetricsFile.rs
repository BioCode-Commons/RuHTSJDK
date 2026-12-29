/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! HTSJDK metrics files with typed rows, headers and aligned histograms.
//!
//! Writing uses the first MetricBase's class and declaration order. Before
//! reading application-defined beans, register a MetricSchema for each class.
//! A schema supplies the field types, constructor defaults and nullability
//! that Java obtains through reflection. No class named by input is executed.
#![allow(non_snake_case)]

use super::{Header, MetricBase, MetricField, StringHeader, VersionHeader};
use crate::htsjdk::samtools::util::{
    java_trim, BufferedLineReader, FormatType, FormatUtil, FormatValue, GzipReader, Histogram,
    HistogramKey, IOUtilError, StringUtil,
};
use crate::htsjdk::samtools::{Defaults, SAMException};
use crate::throwable::is_io_exception;
use java_behavior::stream_buffering::TextOutput;
use std::{
    borrow::{Borrow, Cow},
    cmp::Ordering,
    collections::HashSet,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

const ISO_DATE: &str = "htsjdk.samtools.util.Iso8601Date";

/// The two concrete header classes supplied by HTSJDK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetricHeader {
    String(StringHeader),
    Version(VersionHeader),
}

impl From<StringHeader> for MetricHeader {
    fn from(value: StringHeader) -> Self {
        Self::String(value)
    }
}
impl From<VersionHeader> for MetricHeader {
    fn from(value: VersionHeader) -> Self {
        Self::Version(value)
    }
}
impl MetricHeader {
    pub const STRING_CLASS: &'static str = "htsjdk.samtools.metrics.StringHeader";
    pub const VERSION_CLASS: &'static str = "htsjdk.samtools.metrics.VersionHeader";

    pub fn getClassName(&self) -> &'static str {
        match self {
            Self::String(_) => Self::STRING_CLASS,
            Self::Version(_) => Self::VERSION_CLASS,
        }
    }

    pub fn hashCode(&self) -> i32 {
        match self {
            Self::String(header) => header.hashCode(),
            Self::Version(header) => header.hashCode(),
        }
    }

    fn instantiate(class: &str) -> io::Result<Self> {
        resolve(class, |name| match name {
            Self::STRING_CLASS => Some(Self::String(StringHeader::new())),
            Self::VERSION_CLASS => Some(Self::Version(VersionHeader::new())),
            _ => None,
        })
        .ok_or_else(|| {
            let message = format!("Error load and/or instantiating an instance of {class}");
            invalid_data(SAMException::withMessageAndCause(message, no_class(class)))
        })
    }
}

impl Header for MetricHeader {
    fn toString(&self) -> Option<String> {
        match self {
            Self::String(header) => header.toString(),
            Self::Version(header) => Some(header.toString()),
        }
    }
    fn parse(&mut self, input: &str) -> Result<(), String> {
        match self {
            Self::String(header) => header.parse(input),
            Self::Version(header) => header.parse(input),
        }
    }
}

/// The declared type and initial value of a public metric field.
/// Unboxed primitive fields reject empty cells. Reference fields allow null.
#[derive(Debug, Clone)]
pub struct MetricColumn {
    name: String,
    kind: FormatType<'static>,
    nullable: bool,
    initial: FormatValue,
}

impl MetricColumn {
    pub fn new(name: impl Into<String>, kind: FormatType<'static>) -> Self {
        use FormatType as T;
        let initial = match kind {
            T::Short => FormatValue::Short(0),
            T::Byte | T::Int => FormatValue::Int(0),
            T::Long => FormatValue::Long(0),
            T::Float => FormatValue::Float(0.),
            T::Double => FormatValue::Double(0.),
            T::Boolean => FormatValue::Boolean(false),
            T::Char => FormatValue::Char('\0'),
            _ => FormatValue::Null,
        };
        Self {
            name: name.into(),
            kind,
            nullable: matches!(initial, FormatValue::Null),
            initial,
        }
    }

    /// Boxed primitives also accept an empty cell and default to null.
    pub fn boxed(mut self) -> Self {
        self.nullable = true;
        self.initial = FormatValue::Null;
        self
    }

    /// A field missing from the file keeps its constructor's value.
    pub fn withDefault(mut self, value: impl Into<FormatValue>) -> Self {
        self.initial = value.into();
        self
    }
}

#[derive(Debug, Clone)]
pub struct MetricSchema {
    class: String,
    columns: Vec<MetricColumn>,
}
impl MetricSchema {
    pub fn new(class: impl Into<String>, columns: impl IntoIterator<Item = MetricColumn>) -> Self {
        Self {
            class: class.into(),
            columns: columns.into_iter().collect(),
        }
    }
    pub fn getClassName(&self) -> &str {
        &self.class
    }
    pub fn columns(&self) -> &[MetricColumn] {
        &self.columns
    }

    fn read_row(
        &self,
        line: &str,
        indices: &[usize],
        formatter: &FormatUtil,
    ) -> io::Result<MetricBase> {
        let mut fields: Vec<_> = self
            .columns
            .iter()
            .map(|c| MetricField::new(&c.name, c.initial.clone()))
            .collect();
        let mut values = line.split('\t');
        for (i, &index) in indices.iter().enumerate() {
            let raw = values.next().ok_or_else(|| {
                thrown(
                    ARRAY_INDEX,
                    format!("Index {i} out of bounds for length {i}"),
                )
            })?;
            let column = &self.columns[index];
            let value = if raw.is_empty() {
                FormatValue::Null
            } else {
                formatter
                    .parseObject(raw, column.kind)
                    .map_err(|message| unparseable(raw, column.kind, message))?
            };
            // FormatUtil.parseObject returns an Integer for Byte. Reflective
            // assignment cannot narrow that value to a byte field.
            if (raw.is_empty() && !column.nullable)
                || (!raw.is_empty() && matches!(column.kind, FormatType::Byte))
            {
                let (name, class) = (&column.name, &self.class);
                let (kind, value) = match column.kind {
                    FormatType::Byte if !raw.is_empty() => ("byte", "java.lang.Integer"),
                    FormatType::Byte => ("byte", "null value"),
                    FormatType::Short => ("short", "null value"),
                    FormatType::Int => ("int", "null value"),
                    FormatType::Long => ("long", "null value"),
                    FormatType::Float => ("float", "null value"),
                    FormatType::Double => ("double", "null value"),
                    FormatType::Boolean => ("boolean", "null value"),
                    _ => ("char", "null value"),
                };
                let cause = format!("Can not set {kind} field {class}.{name} to {value}");
                let cause = IOUtilError::new("java.lang.IllegalArgumentException", cause);
                let message = format!("Error setting field {name} on class of type {class}");
                return Err(invalid_data(SAMException::withMessageAndCause(
                    message, cause,
                )));
            }
            fields[index].value = value;
        }
        Ok(MetricBase::withFields(&self.class, fields))
    }
}

/// Maps the histogram key class recorded in the file to a native parser.
/// Implement this alongside HistogramKey for a custom comparable key.
pub trait MetricHistogramKey: HistogramKey {
    fn className() -> &'static str;
    fn parseKey(formatter: &FormatUtil, value: &str) -> Result<Self, String>;
    /// How FormatUtil parses a key, which decides the class of its error.
    fn kind() -> FormatType<'static> {
        FormatType::String
    }
    /// How FormatUtil parses the keys of the class that a file names, or `None` if this type
    /// does not hold them. `known` tells it for the classes that are known.
    fn kindOf<'a>(
        class: &'a str,
        _known: impl Fn(&'a str) -> Option<FormatType<'a>>,
    ) -> Option<FormatType<'a>> {
        // FormatUtil.parseObject returns an Integer for a Byte.
        let byte = class == "java.lang.Byte" && matches!(Self::kind(), FormatType::Int);
        (byte || class == Self::className()).then(Self::kind)
    }
    /// A key of the class for which `kindOf` gave this type.
    fn parseObject(
        formatter: &FormatUtil,
        value: &str,
        _kind: FormatType<'_>,
    ) -> Result<Self, String> {
        Self::parseKey(formatter, value)
    }
    /// `getClass().getName()` of the key.
    fn keyClass(&self) -> &str {
        Self::className()
    }
}

/// A key of whatever class the file names, for a reader that takes any metrics file.
///
/// Keys of different classes are never equal. Enum constants have the order of their names, and
/// the text of a `java.util.Date` is that of `FormatUtil`.
#[derive(Debug, Clone)]
pub struct ObjectKey {
    class: Cow<'static, str>,
    value: FormatValue,
}
impl ObjectKey {
    pub fn value(&self) -> &FormatValue {
        &self.value
    }
}
impl HistogramKey for ObjectKey {
    fn histogramCompare(&self, other: &Self) -> i32 {
        use FormatValue as V;
        match (&self.value, &other.value) {
            (V::Short(a), V::Short(b)) => a.histogramCompare(b),
            (V::Int(a), V::Int(b)) => a.histogramCompare(b),
            (V::Long(a), V::Long(b)) | (V::Date(a), V::Date(b)) => a.histogramCompare(b),
            (V::Float(a), V::Float(b)) => a.histogramCompare(b),
            (V::Double(a), V::Double(b)) => a.histogramCompare(b),
            (V::Boolean(a), V::Boolean(b)) => a.histogramCompare(b),
            (V::Char(a), V::Char(b)) => a.histogramCompare(b),
            (V::Iso8601Date(a), V::Iso8601Date(b)) => a.getTime().histogramCompare(&b.getTime()),
            _ => match self.class.cmp(&other.class) {
                Ordering::Equal => self
                    .histogramText()
                    .histogramCompare(&other.histogramText()),
                order => order as i32,
            },
        }
    }
    fn histogramHashCode(&self) -> i32 {
        use FormatValue as V;
        match &self.value {
            V::Short(v) => v.histogramHashCode(),
            V::Int(v) => v.histogramHashCode(),
            V::Long(v) | V::Date(v) => v.histogramHashCode(),
            V::Float(v) => v.histogramHashCode(),
            V::Double(v) => v.histogramHashCode(),
            V::Boolean(v) => v.histogramHashCode(),
            V::Char(v) => v.histogramHashCode(),
            V::Iso8601Date(v) => v.getTime().histogramHashCode(),
            _ => self.histogramText().histogramHashCode(),
        }
    }
    fn histogramText(&self) -> String {
        use FormatValue as V;
        match &self.value {
            V::Float(v) => v.histogramText(),
            V::Double(v) => v.histogramText(),
            V::Boolean(v) => v.histogramText(),
            value => FormatUtil::new().format(value),
        }
    }
    fn histogramNumber(&self) -> Option<f64> {
        use FormatValue as V;
        match &self.value {
            V::Short(v) => v.histogramNumber(),
            V::Int(v) => v.histogramNumber(),
            V::Long(v) => v.histogramNumber(),
            V::Float(v) => v.histogramNumber(),
            V::Double(v) => v.histogramNumber(),
            _ => None,
        }
    }
}
impl MetricHistogramKey for ObjectKey {
    fn className() -> &'static str {
        "java.lang.Object"
    }
    fn parseKey(formatter: &FormatUtil, value: &str) -> Result<Self, String> {
        Self::parseObject(formatter, value, FormatType::Other(Self::className()))
    }
    fn kindOf<'a>(
        class: &'a str,
        known: impl Fn(&'a str) -> Option<FormatType<'a>>,
    ) -> Option<FormatType<'a>> {
        known(class)
    }
    fn parseObject(
        formatter: &FormatUtil,
        value: &str,
        kind: FormatType<'_>,
    ) -> Result<Self, String> {
        let value = formatter.parseObject(value, kind)?;
        let class = match (&value, kind) {
            (FormatValue::Short(_), _) => i16::className(),
            (FormatValue::Int(_), _) => i32::className(),
            (FormatValue::Long(_), _) => i64::className(),
            (FormatValue::Float(_), _) => f32::className(),
            (FormatValue::Double(_), _) => f64::className(),
            (FormatValue::Boolean(_), _) => bool::className(),
            (FormatValue::Char(_), _) => char::className(),
            (FormatValue::Date(_), _) => "java.util.Date",
            (FormatValue::Iso8601Date(_), _) => ISO_DATE,
            (FormatValue::File(_), _) => "java.io.File",
            (_, FormatType::Enum { name, .. }) => {
                let class = Cow::Owned(name.to_owned());
                return Ok(Self { class, value });
            }
            _ => String::className(),
        };
        let class = Cow::Borrowed(class);
        Ok(Self { class, value })
    }
    fn keyClass(&self) -> &str {
        &self.class
    }
}

macro_rules! numeric_key {
    ($key:ty,$name:literal,$method:ident,$kind:ident) => {
        impl MetricHistogramKey for $key {
            fn className() -> &'static str {
                concat!("java.lang.", $name)
            }
            fn parseKey(formatter: &FormatUtil, value: &str) -> Result<Self, String> {
                formatter.$method(value)
            }
            fn kind() -> FormatType<'static> {
                FormatType::$kind
            }
        }
    };
}
numeric_key!(i16, "Short", parseShort, Short);
numeric_key!(i32, "Integer", parseInt, Int);
numeric_key!(i64, "Long", parseLong, Long);
numeric_key!(f32, "Float", parseFloat, Float);
numeric_key!(f64, "Double", parseDouble, Double);

impl MetricHistogramKey for String {
    fn className() -> &'static str {
        "java.lang.String"
    }
    fn parseKey(_: &FormatUtil, value: &str) -> Result<Self, String> {
        Ok(value.to_owned())
    }
}
impl MetricHistogramKey for bool {
    fn className() -> &'static str {
        "java.lang.Boolean"
    }
    fn parseKey(formatter: &FormatUtil, value: &str) -> Result<Self, String> {
        Ok(formatter.parseBoolean(Some(value)))
    }
}
impl HistogramKey for char {
    fn histogramCompare(&self, other: &Self) -> i32 {
        *self as i32 - *other as i32
    }
    fn histogramHashCode(&self) -> i32 {
        *self as i32
    }
    fn histogramText(&self) -> String {
        self.to_string()
    }
}
impl MetricHistogramKey for char {
    fn className() -> &'static str {
        "java.lang.Character"
    }
    fn parseKey(formatter: &FormatUtil, value: &str) -> Result<Self, String> {
        formatter.parseChar(Some(value))
    }
    fn kind() -> FormatType<'static> {
        FormatType::Char
    }
}

pub struct MetricsFile<K: MetricHistogramKey = i32> {
    column_labels: HashSet<String>,
    headers: Vec<MetricHeader>,
    metrics: Vec<MetricBase>,
    histograms: Vec<Option<Histogram<K>>>,
    schemas: Vec<MetricSchema>,
}

impl<K: MetricHistogramKey> Default for MetricsFile<K> {
    fn default() -> Self {
        Self {
            column_labels: HashSet::new(),
            headers: Vec::new(),
            metrics: Vec::new(),
            histograms: Vec::new(),
            schemas: vec![
                MetricSchema::new("htsjdk.samtools.metrics.MetricBase", []),
                MetricSchema::new("htsjdk.samtools.SamFileValidator$ValidationMetrics", []),
            ],
        }
    }
}

impl<K: MetricHistogramKey> MetricsFile<K> {
    pub const MAJOR_HEADER_PREFIX: &'static str = "## ";
    pub const MINOR_HEADER_PREFIX: &'static str = "# ";
    pub const SEPARATOR: &'static str = "\t";
    pub const HISTO_HEADER: &'static str = "## HISTOGRAM\t";
    pub const METRIC_HEADER: &'static str = "## METRICS CLASS\t";

    pub fn new() -> Self {
        Self::default()
    }
    pub fn withSchema(schema: MetricSchema) -> Self {
        let mut file = Self::new();
        file.registerSchema(schema);
        file
    }
    pub fn registerSchema(&mut self, schema: MetricSchema) {
        if let Some(existing) = self.schemas.iter_mut().find(|s| s.class == schema.class) {
            *existing = schema;
        } else {
            self.schemas.push(schema);
        }
    }
    pub fn addHeader(&mut self, header: impl Into<MetricHeader>) {
        self.headers.push(header.into());
    }
    pub fn getHeaders(&self) -> &[MetricHeader] {
        &self.headers
    }
    pub fn getHeadersByClass(&self, class_name: &str) -> Vec<&MetricHeader> {
        self.headers
            .iter()
            .filter(|h| h.getClassName() == class_name)
            .collect()
    }
    pub fn addMetric(&mut self, bean: MetricBase) {
        self.metrics.push(bean);
    }
    pub fn addAllMetrics(&mut self, beans: impl IntoIterator<Item = MetricBase>) {
        self.metrics.extend(beans);
    }
    pub fn getMetrics(&self) -> &[MetricBase] {
        &self.metrics
    }
    /// Update existing metric rows in place, as a writer retaining its Java
    /// metric beans would. Adding rows still goes through addMetric.
    pub fn getMetricsMut(&mut self) -> &mut [MetricBase] {
        &mut self.metrics
    }
    /// Labels accumulate only on input, including columns whose resolution fails.
    pub fn getMetricsColumnLabels(&self) -> &HashSet<String> {
        &self.column_labels
    }
    pub fn getHistogram(&self) -> Option<&Histogram<K>> {
        self.histograms.first()?.as_ref()
    }
    pub fn getHistogramMut(&mut self) -> Option<&mut Histogram<K>> {
        self.histograms.first_mut()?.as_mut()
    }
    pub fn setHistogram(&mut self, histogram: impl Into<Option<Histogram<K>>>) {
        let value = histogram.into();
        if let Some(first) = self.histograms.first_mut() {
            *first = value;
        } else if value.is_some() {
            self.histograms.push(value);
        }
    }
    pub fn addHistogram(&mut self, histogram: impl Into<Option<Histogram<K>>>) {
        self.histograms.push(histogram.into());
    }
    pub fn getAllHistograms(&self) -> &[Option<Histogram<K>>] {
        &self.histograms
    }
    pub fn getNumHistograms(&self) -> i32 {
        self.histograms.len() as i32
    }

    /// FileWriter uses plain text regardless of the filename suffix.
    /// An incompatible row returns InvalidInput with a SAMException carrying
    /// the Java IllegalArgumentException class. See [MetricBase::withInheritedFields].
    pub fn writeFile(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.write_file(path.as_ref(), self.metrics.iter())
    }

    /// The file that [`Self::writeFile`] gives after adding `rows`, without
    /// keeping them. In Java, a file holds references to rows that the caller
    /// has anyway. Here, it would hold a second and larger copy of them.
    pub fn writeFileWithRows(
        &self,
        path: impl AsRef<Path>,
        rows: impl IntoIterator<Item = MetricBase>,
    ) -> io::Result<()> {
        use std::borrow::Cow;
        let stored = self.metrics.iter().map(Cow::Borrowed);
        self.write_file(
            path.as_ref(),
            stored.chain(rows.into_iter().map(Cow::Owned)),
        )
    }

    fn write_file(
        &self,
        path: &Path,
        rows: impl Iterator<Item = impl Borrow<MetricBase>>,
    ) -> io::Result<()> {
        let file = File::create(path).map_err(|e| {
            let absolute = crate::htsjdk::samtools::util::IOUtil::absolutePath(path)
                .unwrap_or_else(|_| path.to_owned());
            io::Error::new(
                e.kind(),
                format!("Could not write metrics to file: {}", absolute.display()),
            )
        })?;
        self.write_rows(file, rows)
    }

    pub fn write(&self, output: impl Write) -> io::Result<()> {
        self.write_rows(output, self.metrics.iter())
    }

    fn write_rows(
        &self,
        output: impl Write,
        rows: impl Iterator<Item = impl Borrow<MetricBase>>,
    ) -> io::Result<()> {
        let mut writer = MetricWriter(TextOutput::new(output));
        self.write_sections(&mut writer, rows).map_err(|e| {
            // Java closes only the FileWriter.
            let _ = writer.0.close_encoder();
            if is_io_exception(&e) {
                let kind = e.kind();
                let message = "Could not write metrics file.";
                io::Error::new(kind, SAMException::withMessageAndCause(message, e))
            } else {
                e
            }
        })
    }

    fn write_sections<R: Borrow<MetricBase>>(
        &self,
        out: &mut impl Write,
        mut rows: impl Iterator<Item = R>,
    ) -> io::Result<()> {
        let formatter = FormatUtil::new();
        for h in &self.headers {
            writeln!(out, "{}{}", Self::MAJOR_HEADER_PREFIX, h.getClassName())?;
            writeln!(
                out,
                "{}{}",
                Self::MINOR_HEADER_PREFIX,
                h.toString().as_deref().unwrap_or("null")
            )?;
        }
        writeln!(out)?;
        if let Some(first_row) = rows.next() {
            let first: &MetricBase = first_row.borrow();
            writeln!(out, "{}{}", Self::METRIC_HEADER, first.getClassName())?;
            let fields = first.fields();
            for (n, f) in fields.iter().enumerate() {
                write_cell(out, &f.name, n + 1 == fields.len())?;
            }
            let mut next = None;
            loop {
                let row = next.as_ref().map_or(first, R::borrow);
                let mut remaining = fields.len();
                // Field.get checks its declaring class at access time. A row
                // may inherit that field or hide it with another of the same name.
                for (owner, columns) in first.declarations() {
                    let Some(column) = columns.first() else {
                        continue;
                    };
                    let (_, values) = row
                        .declarations()
                        .find(|(class, _)| *class == owner)
                        .ok_or_else(|| self.incompatible_row(owner, column, row))?;
                    for (n, field) in columns.iter().enumerate() {
                        let source = values
                            .get(n)
                            .filter(|f| f.name == field.name)
                            .or_else(|| values.iter().find(|f| f.name == field.name))
                            .ok_or_else(|| {
                                io::Error::other(SAMException::withMessage(format!(
                                    "Could not read property {} from class of type class {}",
                                    field.name,
                                    row.getClassName()
                                )))
                            })?;
                        let value = formatter.format(&source.value);
                        remaining -= 1;
                        let text = StringUtil::assertCharactersNotInString(&value, &['\t', '\n'])
                            .map_err(argument)?;
                        write_cell(out, text, remaining == 0)?;
                    }
                }
                next = rows.next();
                if next.is_none() {
                    break;
                }
            }
            out.flush()?;
        }
        writeln!(out)?;
        self.print_histograms(out, &formatter)?;
        writeln!(out)?;
        out.flush()
    }

    fn incompatible_row(&self, owner: &str, field: &MetricField, row: &MetricBase) -> io::Error {
        use FormatType as T;
        use FormatValue as V;
        let column = self
            .schemas
            .iter()
            .find(|s| s.class == owner)
            .and_then(|s| s.columns.iter().find(|c| c.name == field.name));
        let kind = column.map_or_else(
            || match &field.value {
                V::Short(_) => T::Short,
                V::Int(_) => T::Int,
                V::Long(_) => T::Long,
                V::Float(_) => T::Float,
                V::Double(_) => T::Double,
                V::Boolean(_) => T::Boolean,
                V::Char(_) => T::Char,
                V::String(_) => T::String,
                V::File(_) => T::File,
                V::Date(_) => T::Date,
                V::Iso8601Date(_) => T::Iso8601Date,
                V::Null | V::Object(_) | V::Enum(_) => T::Other("java.lang.Object"),
            },
            |c| c.kind,
        );
        let boxed = column.is_some_and(|c| c.nullable);
        let primitive = |raw, class| if boxed { class } else { raw };
        let ty = match kind {
            T::Byte => primitive("byte", "java.lang.Byte"),
            T::Short => primitive("short", "java.lang.Short"),
            T::Int => primitive("int", "java.lang.Integer"),
            T::Long => primitive("long", "java.lang.Long"),
            T::Float => primitive("float", "java.lang.Float"),
            T::Double => primitive("double", "java.lang.Double"),
            T::Boolean => primitive("boolean", "java.lang.Boolean"),
            T::Char => primitive("char", "java.lang.Character"),
            T::String => "java.lang.String",
            T::File => "java.io.File",
            T::Date => "java.util.Date",
            T::Iso8601Date => "htsjdk.samtools.util.Iso8601Date",
            T::Enum { name, .. } | T::Other(name) => name,
        };
        argument(format!(
            "Can not set {ty} field {owner}.{} to {}",
            field.name,
            row.getClassName()
        ))
    }

    fn print_histograms(&self, out: &mut impl Write, formatter: &FormatUtil) -> io::Result<()> {
        let mut nonempty = Vec::new();
        for slot in &self.histograms {
            let hist=slot.as_ref().ok_or_else(|| io::Error::other(SAMException::nullPointer("Cannot invoke \"htsjdk.samtools.util.Histogram.isEmpty()\" because \"histo\" is null")))?;
            if !hist.isEmpty() {
                nonempty.push(hist);
            }
        }
        let Some(&first) = nonempty.first() else {
            return Ok(());
        };
        // HTSJDK's TreeSet merges all keys under the first nonempty
        // histogram's comparator, retaining the first key for each tie.
        let compare = |a: &K, b: &K| match first.comparator() {
            Some(cmp) => cmp(a, b),
            None => a.histogramCompare(b),
        };
        let mut keys: Vec<&K> = nonempty.iter().flat_map(|h| h.keySet()).collect();
        keys.sort_by(|a, b| compare(a, b).cmp(&0));
        keys.dedup_by(|a, b| compare(a, b) == 0);
        writeln!(out, "{}{}", Self::HISTO_HEADER, keys[0].keyClass())?;
        write!(out, "{}", checked(first.getBinLabel())?)?;
        for h in &nonempty {
            write!(out, "\t{}", checked(h.getValueLabel())?)?;
        }
        writeln!(out)?;
        for key in keys {
            write!(out, "{}", key.histogramText())?;
            for h in &nonempty {
                let value = h.get(key).map_or(0., |b| b.getValue());
                write!(out, "\t{}", formatter.formatDouble(value))?;
            }
            writeln!(out)?;
        }
        Ok(())
    }

    /// Append sections to this instance. As in HTSJDK, already parsed
    /// headers, rows and columns remain visible if a later line fails.
    pub fn read(&mut self, input: impl Read) -> io::Result<()> {
        let mut reader = BufferedLineReader::ofJava(input);
        let mut read_line = || {
            reader.readLine().map_err(|e| {
                let message = "Could not read metrics from reader.";
                io::Error::new(e.kind(), SAMException::withMessageAndCause(message, e))
            })
        };
        let formatter = FormatUtil::new();
        let mut pending: Option<MetricHeader> = None;
        let mut line = read_line()?;
        while let Some(raw) = line.as_deref() {
            let text = java_trim(raw);
            if text.starts_with(Self::METRIC_HEADER) || text.starts_with(Self::HISTO_HEADER) {
                break;
            }
            if let Some(class) = text.strip_prefix(Self::MAJOR_HEADER_PREFIX) {
                if pending.is_some() {
                    let message = "Consecutive header class lines encountered.";
                    return Err(thrown(ILLEGAL_STATE, message));
                }
                pending = Some(MetricHeader::instantiate(java_trim(class))?);
            } else if let Some(value) = text.strip_prefix(Self::MINOR_HEADER_PREFIX) {
                let mut header = pending.take().ok_or_else(|| {
                    let message = format!("Header class must precede header value:{text}");
                    thrown(ILLEGAL_STATE, message)
                })?;
                header
                    .parse(value)
                    .map_err(|message| thrown(ARRAY_INDEX, message))?;
                self.headers.push(header);
            } else if !text.is_empty() {
                return Err(sam_exception(format!(
                    "Illegal state. Found following string in metrics file header: {text}"
                )));
            }
            line = read_line()?;
        }

        if let Some(record) = line
            .as_deref()
            .map(java_trim)
            .and_then(|s| s.strip_prefix(Self::METRIC_HEADER))
        {
            let class = record.split('\t').next().unwrap_or_default();
            let schema = resolve(class, |name| {
                self.schemas.iter().find(|schema| schema.class == name)
            })
            .ok_or_else(|| {
                let message = format!("Could not locate class with name {class}");
                let cause = no_class(class);
                if class.contains('.') {
                    invalid_data(SAMException::withMessageAndCause(message, cause))
                } else {
                    invalid_data(cause)
                }
            })?;
            let names = read_line()?.ok_or_else(missing_labels)?;
            let names = split(&names);
            self.column_labels
                .extend(names.iter().map(|s| (*s).to_owned()));
            let mut indices = Vec::with_capacity(names.len());
            for name in names {
                indices.push(
                    schema
                        .columns
                        .iter()
                        .position(|c| c.name == name)
                        .ok_or_else(|| {
                            sam_exception(format!(
                                "Could not get field with name {name} from class {}",
                                schema.class
                            ))
                        })?,
                );
            }
            line = read_line()?;
            while let Some(raw) = line.as_deref() {
                if java_trim(raw).is_empty() {
                    break;
                }
                self.metrics
                    .push(schema.read_row(raw, &indices, &formatter)?);
                line = read_line()?;
            }
        }
        while line
            .as_deref()
            .is_some_and(|s| !java_trim(s).starts_with(Self::MAJOR_HEADER_PREFIX))
        {
            line = read_line()?;
        }
        if let Some(record) = line
            .as_deref()
            .map(java_trim)
            .and_then(|s| s.strip_prefix(Self::HISTO_HEADER))
        {
            let class = java_trim(record.split('\t').next().unwrap_or_default());
            let schemas = &self.schemas;
            let holds = |name: &str| {
                let kind = K::kindOf(name, |name| known(name, schemas));
                kind.map(|_| name.to_owned())
            };
            let class = resolve(class, holds).ok_or_else(|| {
                if class.contains('.') {
                    sam_exception(format!("Could not load class with name {class}"))
                } else {
                    invalid_data(no_class(class))
                }
            })?;
            let kind = K::kindOf(&class, |name| known(name, schemas)).unwrap_or(K::kind());
            let labels = read_line()?.ok_or_else(missing_labels)?;
            let labels = split(&labels);
            for &value_label in labels.iter().skip(1) {
                self.histograms
                    .push(Some(Histogram::withLabels(labels[0], value_label)));
            }
            // Repeated reads append the new columns, but counts in a row
            // still start at histogram zero, just like the Java list lookup.
            while let Some(raw) = read_line()? {
                if raw.is_empty() {
                    break;
                }
                let mut fields = java_trim(&raw).split('\t');
                let key = fields.next().unwrap_or_default();
                // The first key shows whether FormatUtil knows the class.
                let key = K::parseObject(&formatter, key, kind)
                    .map_err(|message| unparseable(key, kind, message))?;
                for (i, value) in fields.enumerate() {
                    let count = formatter
                        .parseDouble(value)
                        .map_err(|message| unparseable(value, FormatType::Double, message))?;
                    let len = self.histograms.len();
                    let hist = self.histograms.get_mut(i).ok_or_else(|| {
                        let class = "java.lang.IndexOutOfBoundsException";
                        thrown(class, format!("Index {i} out of bounds for length {len}"))
                    })?;
                    let hist = hist.as_mut().ok_or_else(|| {
                        let message = "Cannot invoke \"htsjdk.samtools.util.Histogram.increment(java.lang.Comparable, double)\" because the return value of \"java.util.List.get(int)\" is null";
                        thrown("java.lang.NullPointerException", message)
                    })?;
                    hist.incrementBy(key.clone(), count);
                }
            }
        }
        Ok(())
    }

    pub fn equals(&self, other: &Self) -> bool {
        self.areHeadersEqual(other) && self.areMetricsEqual(other) && self.areHistogramsEqual(other)
    }
    pub fn areHeadersEqual(&self, other: &Self) -> bool {
        self.headers == other.headers
    }
    pub fn areMetricsEqual(&self, other: &Self) -> bool {
        self.metrics.len() == other.metrics.len()
            && self
                .metrics
                .iter()
                .zip(&other.metrics)
                .all(|(a, b)| a.equals(b))
    }
    pub fn areHistogramsEqual(&self, other: &Self) -> bool {
        self.histograms == other.histograms
    }

    /// Java deliberately excludes histogram values from this hash.
    pub fn hashCode(&self) -> i32 {
        let headers = self
            .headers
            .iter()
            .fold(1i32, |v, h| v.wrapping_mul(31).wrapping_add(h.hashCode()));
        let metrics = self
            .metrics
            .iter()
            .fold(1i32, |v, m| v.wrapping_mul(31).wrapping_add(m.hashCode()));
        headers.wrapping_mul(31).wrapping_add(metrics)
    }

    /// A schema may be omitted for header-only and histogram-only files.
    /// The application supplies its declaration when reading custom beans.
    fn load(path: &Path, schema: Option<&MetricSchema>, gzip: bool) -> io::Result<Self> {
        let mut result = Self::new();
        if let Some(schema) = schema {
            result.registerSchema(schema.clone());
        }
        let file = File::open(path)?;
        if gzip
            && path.file_name().is_some_and(|name| {
                [".gz", ".gzip", ".bfq"]
                    .iter()
                    .any(|e| name.to_string_lossy().ends_with(*e))
            })
        {
            let input = GzipReader::from_read(file, Some(path))?;
            result.read(input.text(Defaults::NON_ZERO_BUFFER_SIZE as usize))?;
        } else {
            result.read(file)?;
        }
        Ok(result)
    }

    pub fn readBeans(path: impl AsRef<Path>) -> io::Result<Vec<MetricBase>> {
        Ok(Self::load(path.as_ref(), None, true)?.metrics)
    }
    pub fn readBeansWithSchema(
        path: impl AsRef<Path>,
        schema: &MetricSchema,
    ) -> io::Result<Vec<MetricBase>> {
        Ok(Self::load(path.as_ref(), Some(schema), true)?.metrics)
    }
    pub fn readHeaders(path: impl AsRef<Path>) -> io::Result<Vec<MetricHeader>> {
        Ok(Self::load(path.as_ref(), None, false)?.headers)
    }
    pub fn readHeadersWithSchema(
        path: impl AsRef<Path>,
        schema: &MetricSchema,
    ) -> io::Result<Vec<MetricHeader>> {
        Ok(Self::load(path.as_ref(), Some(schema), false)?.headers)
    }
    pub fn areMetricsEqualFiles(
        file1: impl AsRef<Path>,
        file2: impl AsRef<Path>,
    ) -> io::Result<bool> {
        Self::compareFiles(file1, file2, None, false)
    }
    pub fn areMetricsAndHistogramsEqual(
        file1: impl AsRef<Path>,
        file2: impl AsRef<Path>,
    ) -> io::Result<bool> {
        Self::compareFiles(file1, file2, None, true)
    }
    /// File comparisons ignore headers. Both inputs use the same registered
    /// bean declaration. Histogram comparison is optional.
    pub fn compareFiles(
        file1: impl AsRef<Path>,
        file2: impl AsRef<Path>,
        schema: Option<&MetricSchema>,
        histograms: bool,
    ) -> io::Result<bool> {
        let a = Self::load(file1.as_ref(), schema, false)?;
        let b = Self::load(file2.as_ref(), schema, false)?;
        Ok(a.areMetricsEqual(&b) && (!histograms || a.areHistogramsEqual(&b)))
    }
}

fn argument(message: impl Into<String>) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        SAMException::illegalArgument(message),
    )
}

/// The `BufferedWriter` for `write!`. After a failure only full buffers and flushed sections are visible.
struct MetricWriter<W: Write>(TextOutput<W>);

impl<W: Write> Write for MetricWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // All pieces come from strings and the ASCII column separators.
        let text = std::str::from_utf8(bytes).map_err(|e| invalid(e.to_string()))?;
        self.0.write_str(text)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn sam_exception(message: String) -> io::Error {
    invalid_data(SAMException::withMessage(message))
}
/// An error that HTSJDK does not turn into a SAMException.
fn thrown(class: &'static str, message: impl Into<String>) -> io::Error {
    invalid_data(IOUtilError::new(class, message))
}
fn invalid_data(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}
const ILLEGAL_STATE: &str = "java.lang.IllegalStateException";
const ARRAY_INDEX: &str = "java.lang.ArrayIndexOutOfBoundsException";
/// What `loadClass` throws. A name without a package fails when it looks for the last point.
fn no_class(name: &str) -> IOUtilError {
    if name.contains('.') {
        return IOUtilError::new("java.lang.ClassNotFoundException", name);
    }
    let length = name.encode_utf16().count();
    let message = format!("begin -1, end {length}, length {length}");
    IOUtilError::new("java.lang.StringIndexOutOfBoundsException", message)
}
/// What `FormatUtil.parseObject` throws for this value.
fn unparseable(value: &str, kind: FormatType<'_>, message: String) -> io::Error {
    let class = match kind {
        FormatType::Char => return sam_exception(message),
        FormatType::Date => {
            let cause = format!("Unparseable date: \"{value}\"");
            let cause = IOUtilError::new("java.text.ParseException", cause);
            return invalid_data(SAMException::withMessageAndCause(message, cause));
        }
        FormatType::Iso8601Date => "htsjdk.samtools.util.DateParser$InvalidDateException",
        FormatType::Enum { .. } => "java.lang.IllegalArgumentException",
        FormatType::Other(_) => "java.security.InvalidParameterException",
        _ => "java.lang.NumberFormatException",
    };
    thrown(class, message)
}
fn missing_labels() -> io::Error {
    thrown("java.lang.NullPointerException", "Cannot invoke \"String.split(String)\" because the return value of \"java.io.BufferedReader.readLine()\" is null")
}
fn split(text: &str) -> Vec<&str> {
    let trimmed = text.trim_end_matches('\t');
    if trimmed.is_empty() && !text.is_empty() {
        Vec::new()
    } else {
        trimmed.split('\t').collect()
    }
}
fn checked(text: &str) -> io::Result<&str> {
    StringUtil::assertCharactersNotInString(text, &['\t', '\n']).map_err(invalid)
}
fn write_cell(out: &mut impl Write, text: &str, last: bool) -> io::Result<()> {
    out.write_all(text.as_bytes())?;
    out.write_all(if last { b"\n" } else { b"\t" })
}

/// Try a fully-qualified name first, then HTSJDK's historical package
/// aliases and its fallback from a nested class to a top-level bean.
/// The type of a class for FormatUtil, if there is such a class. HTSJDK asks the class loader; here
/// these are the classes of FormatUtil, the metrics classes with the enums of their columns, and the
/// other classes listed below.
fn known<'a>(name: &'a str, schemas: &'a [MetricSchema]) -> Option<FormatType<'a>> {
    const OTHER: &[&str] = &[
        "htsjdk.samtools.SAMFileHeader",
        "htsjdk.samtools.SAMReadGroupRecord",
        "htsjdk.samtools.SAMRecord",
        "htsjdk.samtools.metrics.Header",
        "htsjdk.samtools.metrics.StringHeader",
        "htsjdk.samtools.metrics.VersionHeader",
        "htsjdk.samtools.util.ComparableTuple",
        "htsjdk.samtools.util.Histogram",
        "htsjdk.samtools.util.Interval",
        "htsjdk.samtools.util.Locatable",
        "htsjdk.samtools.util.Tuple",
        "java.io.Serializable",
        "java.lang.CharSequence",
        "java.lang.Class",
        "java.lang.Comparable",
        "java.lang.Exception",
        "java.lang.Number",
        "java.lang.Object",
        "java.lang.Runnable",
        "java.lang.StringBuilder",
        "java.lang.Thread",
        "java.lang.Void",
        "java.math.BigDecimal",
        "java.math.BigInteger",
        "java.util.ArrayList",
        "java.util.Collection",
        "java.util.HashMap",
        "java.util.HashSet",
        "java.util.LinkedHashMap",
        "java.util.List",
        "java.util.Map",
        "java.util.Set",
        "java.util.TreeMap",
        "java.util.UUID",
    ];
    Some(match name {
        "java.lang.Short" => FormatType::Short,
        "java.lang.Integer" => FormatType::Int,
        "java.lang.Long" => FormatType::Long,
        "java.lang.Float" => FormatType::Float,
        "java.lang.Double" => FormatType::Double,
        "java.lang.Boolean" => FormatType::Boolean,
        "java.lang.Byte" => FormatType::Byte,
        "java.lang.Character" => FormatType::Char,
        "java.lang.String" => FormatType::String,
        "java.util.Date" => FormatType::Date,
        "java.io.File" => FormatType::File,
        ISO_DATE => FormatType::Iso8601Date,
        "java.lang.Enum" => FormatType::Enum {
            name,
            constants: &[],
        },
        _ if OTHER.contains(&name) || schemas.iter().any(|schema| schema.class == name) => {
            FormatType::Other(name)
        }
        _ => {
            let mut kinds = schemas.iter().flat_map(|s| &s.columns).map(|c| c.kind);
            return kinds
                .find(|kind| matches!(kind, FormatType::Enum { name: n, .. } if *n == name));
        }
    })
}
fn resolve<T>(name: &str, lookup: impl Fn(&str) -> Option<T>) -> Option<T> {
    const PACKAGES: &[&str] = &[
        "edu.mit.broad.picard.genotype.concordance",
        "edu.mit.broad.picard.genotype.fingerprint",
        "edu.mit.broad.picard.ic",
        "edu.mit.broad.picard.illumina",
        "edu.mit.broad.picard.jumping",
        "edu.mit.broad.picard.quality",
        "edu.mit.broad.picard.samplevalidation",
        "htsjdk.samtools.analysis",
        "htsjdk.samtools.analysis.directed",
        "htsjdk.samtools.sam",
        "htsjdk.samtools.metrics",
        "picard.sam",
        "picard.metrics",
        "picard.illumina",
        "picard.analysis",
        "picard.analysis.directed",
        "picard.vcf",
    ];
    if let Some(value) = lookup(name) {
        return Some(value);
    }
    let (_, suffix) = name.rsplit_once('.')?;
    for package in PACKAGES {
        if let Some(value) = lookup(&format!("{package}.{suffix}")) {
            return Some(value);
        }
        if let Some((_, nested)) = name.rsplit_once('$') {
            if let Some(value) = lookup(&format!("{package}.{nested}")) {
                return Some(value);
            }
        }
    }
    None
}
