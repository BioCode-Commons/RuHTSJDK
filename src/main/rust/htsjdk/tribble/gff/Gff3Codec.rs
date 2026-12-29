//! GFF3 decoding with deferred relationship resolution. Deep mode queues
//! features until a flush directive or EOF. Location decoding always uses
//! shallow mode, so the input advances by at most one line.
#![allow(non_snake_case, non_camel_case_types)]

use super::{Gff3BaseData, Gff3Constants as Keys, Gff3Feature, Gff3FeatureImpl, SequenceRegion};
use crate::htsjdk::samtools::util::java_trim;
use crate::htsjdk::samtools::SAMException;
use crate::htsjdk::{
    samtools::util::{
        decode_utf8, FileExtensions, FormatUtil, GzipReader, IOUtil, IOUtilError, Locatable, Log,
    },
    tribble::{
        annotation::Strand,
        index::tabix::TabixFormat,
        readers::{AsciiLineReaderIterator, LineIterator, LineIteratorImpl, SynchronousLineReader},
        util::local_path,
        AsciiFeatureCodec, CodecSource, FeatureCodec, TribbleException,
    },
};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    fmt,
    fs::File,
    io::{self, Read},
    path::Path,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum DecodeDepth {
    DEEP,
    SHALLOW,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Gff3Directive {
    VERSION3_DIRECTIVE,
    SEQUENCE_REGION_DIRECTIVE,
    FLUSH_DIRECTIVE,
    FASTA_DIRECTIVE,
}

macro_rules! java_enum {
    ($t:ident, $($name:ident),+) => {
        impl $t{
            pub const fn ordinal(self)->i32{self as i32}
            pub const fn name(self)->&'static str{match self{$(Self::$name=>stringify!($name)),+}}
            pub fn valueOf(name:&str)->Result<Self,String>{Self::values().into_iter().find(|v|v.name()==name).ok_or_else(||format!("No enum constant htsjdk.tribble.gff.Gff3Codec.{}.{name}",stringify!($t)))}
        }
        impl fmt::Display for $t{
            fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str(self.name())}
        }
    };
}
java_enum!(DecodeDepth, DEEP, SHALLOW);
java_enum!(
    Gff3Directive,
    VERSION3_DIRECTIVE,
    SEQUENCE_REGION_DIRECTIVE,
    FLUSH_DIRECTIVE,
    FASTA_DIRECTIVE
);

impl DecodeDepth {
    pub const fn values() -> [Self; 2] {
        [Self::DEEP, Self::SHALLOW]
    }
}
impl Gff3Directive {
    pub const fn values() -> [Self; 4] {
        [
            Self::VERSION3_DIRECTIVE,
            Self::SEQUENCE_REGION_DIRECTIVE,
            Self::FLUSH_DIRECTIVE,
            Self::FASTA_DIRECTIVE,
        ]
    }
    pub fn toDirective(line: &str) -> Option<Self> {
        match line {
            "###" => Some(Self::FLUSH_DIRECTIVE),
            "##FASTA" => Some(Self::FASTA_DIRECTIVE),
            _ => {
                if let Some(rest) = line.strip_prefix("##gff-version") {
                    let token = rest.trim_start_matches(java_space);
                    if token.len() == rest.len() {
                        return None;
                    }
                    let mut parts = token.split('.');
                    return (parts.next() == Some("3")
                        && parts.all(|p| p.bytes().all(|b| b.is_ascii_digit())))
                    .then_some(Self::VERSION3_DIRECTIVE);
                }
                let rest = line.strip_prefix("##sequence-region")?;
                if !rest.starts_with(java_space) {
                    return None;
                }
                let (head, end) = rest.rsplit_once(' ')?;
                let (name, start) = head.rsplit_once(' ')?;
                let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                (name.len() > 1 && digits(start) && digits(end))
                    .then_some(Self::SEQUENCE_REGION_DIRECTIVE)
            }
        }
    }
}

fn java_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}
fn invalid(error: TribbleException) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}
fn problem(message: impl Into<String>) -> io::Error {
    invalid(TribbleException::new(message))
}

/// An exception of Java's own classes, which the readers of features pass on or look at.
fn java_error(class: &'static str, message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, IOUtilError::new(class, message))
}
fn number_format(message: String) -> IOUtilError {
    IOUtilError::new("java.lang.NumberFormatException", message)
}

// URLDecoder consumes each uninterrupted run of percent escapes as one
// UTF-8 byte string. A literal plus is decoded to a space.
fn unescape(value: &str) -> io::Result<String> {
    let illegal = |message: String| java_error("java.lang.IllegalArgumentException", message);
    if memchr::memchr2(b'%', b'+', value.as_bytes()).is_none() {
        return Ok(value.to_owned());
    }
    let mut result = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '+' => result.push(' '),
            '%' => {
                let mut bytes = Vec::new();
                loop {
                    let (Some(a), Some(b)) = (chars.next(), chars.next()) else {
                        return Err(illegal(
                            "URLDecoder: Incomplete trailing escape (%) pattern".into(),
                        ));
                    };
                    let index = usize::from(a.is_ascii_hexdigit() || a == '+' || a == '-');
                    let number=i32::from_str_radix(&format!("{a}{b}"),16)
                        .map_err(|_|illegal(format!("URLDecoder: Illegal hex characters in escape (%) pattern - Error at index {index} in: \"{a}{b}\"")))?;
                    if number < 0 {
                        return Err(illegal("URLDecoder: Illegal hex characters in escape (%) pattern - negative value".into()));
                    }
                    bytes.push(number as u8);
                    if chars.next_if_eq(&'%').is_none() {
                        break;
                    }
                }
                result.push_str(&decode_utf8(bytes));
            }
            _ => result.push(ch),
        }
    }
    Ok(result)
}

#[derive(Default)]
struct Pending {
    active: VecDeque<Gff3FeatureImpl>,
    ready: VecDeque<Gff3FeatureImpl>,
    by_id: HashMap<String, Vec<Gff3FeatureImpl>>,
    awaiting_parent: HashMap<String, Vec<Gff3FeatureImpl>>,
}
impl Pending {
    fn flush(&mut self) {
        self.ready.append(&mut self.active);
        self.by_id.clear();
        self.awaiting_parent.clear();
    }
    fn link(&mut self, feature: &Gff3FeatureImpl) -> io::Result<()> {
        for id in feature.getAttribute(Keys::PARENT_ATTRIBUTE_KEY) {
            if let Some(parents) = self.by_id.get(id) {
                for parent in parents {
                    feature.addParent(parent).map_err(invalid)?;
                }
            }
            let waiting = self.awaiting_parent.entry(id.clone()).or_default();
            if !waiting.contains(feature) {
                waiting.push(feature.clone());
            }
        }
        if let Some(id) = feature.getID() {
            let partners = self.by_id.entry(id.to_owned()).or_default();
            for partner in partners.iter() {
                feature.addCoFeature(partner).map_err(invalid)?;
            }
            if !partners.contains(feature) {
                partners.push(feature.clone());
            }
            if let Some(children) = self.awaiting_parent.get(id) {
                for child in children {
                    child.addParent(feature).map_err(invalid)?;
                }
            }
        }
        Ok(())
    }
}

pub struct Gff3Codec {
    depth: DecodeDepth,
    exclude: Box<dyn Fn(&str) -> bool>,
    current_line: i32,
    reached_fasta: bool,
    comments: Vec<(i32, String)>,
    regions: Vec<SequenceRegion>,
    region_ids: HashMap<String, usize>,
    pending: RefCell<Pending>,
}

impl Default for Gff3Codec {
    fn default() -> Self {
        Self::new()
    }
}

impl Gff3Codec {
    pub fn new() -> Self {
        Self::withDecodeDepth(DecodeDepth::DEEP)
    }
    pub fn withDecodeDepth(depth: DecodeDepth) -> Self {
        Self::withAttributeFilter(depth, |_| false).expect("default filter accepts all keys")
    }
    pub fn withAttributeFilter(
        depth: DecodeDepth,
        exclude: impl Fn(&str) -> bool + 'static,
    ) -> Result<Self, String> {
        for key in [
            Keys::PARENT_ATTRIBUTE_KEY,
            Keys::ID_ATTRIBUTE_KEY,
            Keys::NAME_ATTRIBUTE_KEY,
        ] {
            if exclude(key) {
                return Err(format!("Predicate should always accept {key}"));
            }
        }
        Ok(Self {
            depth,
            exclude: Box::new(exclude),
            current_line: 0,
            reached_fasta: false,
            comments: Vec::new(),
            regions: Vec::new(),
            region_ids: HashMap::new(),
            pending: RefCell::default(),
        })
    }
    pub fn getSequenceRegions(&self) -> &[SequenceRegion] {
        &self.regions
    }
    pub fn getCommentsWithLineNumbers(&self) -> &[(i32, String)] {
        &self.comments
    }
    pub fn getCommentTexts(&self) -> Vec<&str> {
        self.comments.iter().map(|(_, s)| s.as_str()).collect()
    }
    pub fn extractSingleAttribute(
        values: Option<&[String]>,
    ) -> Result<Option<&str>, TribbleException> {
        Gff3BaseData::single(values.unwrap_or_default())
    }
    pub fn decodeAttributeValue(value: &str) -> io::Result<Vec<String>> {
        let mut values = Vec::with_capacity(1 + value.matches(Keys::VALUE_DELIMITER).count());
        for part in value.split(Keys::VALUE_DELIMITER) {
            values.push(unescape(java_trim(part))?);
        }
        Ok(values)
    }
    fn parse_attributes(text: &str) -> io::Result<Vec<(String, Vec<String>)>> {
        let mut attributes = Vec::new();
        if text != "." {
            attributes.reserve_exact(1 + text.matches(Keys::ATTRIBUTE_DELIMITER).count());
            for field in text.split(Keys::ATTRIBUTE_DELIMITER) {
                let mut parts = field.split(Keys::KEY_VALUE_SEPARATOR);
                let key = parts.next().unwrap();
                let Some(value) = parts.next().filter(|_| parts.next().is_none()) else {
                    return Err(problem(format!("Attribute string {text} is invalid")));
                };
                let key = unescape(java_trim(key))?;
                let values = Self::decodeAttributeValue(java_trim(value))?;
                if let Some((_, previous)) = attributes.iter_mut().find(|(k, _)| k == &key) {
                    *previous = values;
                } else {
                    attributes.push((key, values));
                }
            }
        }
        Ok(attributes)
    }
    /// The record in a line that is neither a directive nor a comment. The state of the codec has
    /// no part in this. So a thread can do it before the codec comes to the line, and
    /// [`Self::decodeShallow`] takes the result.
    pub fn parseLine(
        line: &str,
        current_line: i32,
        filter_out_attribute: impl Fn(&str) -> bool,
    ) -> io::Result<Gff3BaseData> {
        let mut fields = [""; 9];
        let mut count = 0;
        for field in line.split(Keys::FIELD_DELIMITER) {
            if let Some(place) = fields.get_mut(count) {
                *place = field;
            }
            count += 1;
        }
        if count != 9 {
            return Err(problem(format!("Found an invalid number of columns in the given Gff3 file at line + {current_line} - Given: {count} Expected: 9 : {line}")));
        }
        let contig = unescape(fields[0])?;
        let source = unescape(fields[1])?;
        let kind = unescape(fields[2])?;
        let parser = FormatUtil::new();
        let bad_number = |message: String| {
            invalid(TribbleException::withMessageAndCause(
                format!("Cannot read integer value for start/end position from line {current_line}.  Line is: {line}"),
                number_format(message),
            ))
        };
        let start = parser.parseInt(fields[3]).map_err(bad_number)?;
        let end = parser.parseInt(fields[4]).map_err(bad_number)?;
        let score = match fields[5] {
            "." => -1.0,
            token @ ("?" | "-?") => {
                return Err(bad_number(format!("For input string: \"{token}\"")))
            }
            token => parser.parseDouble(token).map_err(bad_number)?,
        };
        let phase = if fields[7] == "." {
            -1
        } else {
            parser.parseInt(fields[7]).map_err(bad_number)?
        };
        let strand = Strand::decode(fields[6]);
        let mut attributes = Self::parse_attributes(fields[8])?;
        attributes.retain(|(key, _)| !filter_out_attribute(key));
        Gff3BaseData::new(
            contig, source, kind, start, end, score, strand, phase, attributes,
        )
        .map_err(invalid)
    }
    /// The part of `decode` before a feature is parsed. False: the line has none.
    fn has_feature(&mut self, line: &str) -> io::Result<bool> {
        self.current_line = self.current_line.wrapping_add(1);
        if self.reached_fasta {
            self.pending.get_mut().flush();
        } else if line.starts_with('>') {
            self.reached_fasta = true;
        } else if line.starts_with(Keys::DIRECTIVE_START) {
            self.directive(line)?;
        } else if let Some(comment) = line.strip_prefix(Keys::COMMENT_START) {
            self.comments.push((self.current_line, comment.to_owned()));
        } else {
            return Ok(true);
        }
        Ok(false)
    }
    /// What `decodeLine` gives for depth SHALLOW, without the relations that such a feature never
    /// has. `parse` gets the number of the line and gives the result of [`Self::parseLine`].
    pub fn decodeShallow(
        &mut self,
        line: &str,
        parse: impl FnOnce(i32) -> io::Result<Gff3BaseData>,
    ) -> io::Result<Option<Gff3BaseData>> {
        if !self.has_feature(line)? {
            return Ok(None);
        }
        let feature = parse(self.current_line)?;
        self.validate(&feature)?;
        Ok(Some(feature))
    }
    fn directive(&mut self, line: &str) -> io::Result<()> {
        match Gff3Directive::toDirective(line) {
            Some(Gff3Directive::SEQUENCE_REGION_DIRECTIVE) => {
                let fields: Vec<_> = line.split(java_space).filter(|s| !s.is_empty()).collect();
                let number = |i: usize| {
                    let field = fields.get(i).ok_or_else(|| {
                        java_error(
                            "java.lang.ArrayIndexOutOfBoundsException",
                            format!("Index {i} out of bounds for length {}", fields.len()),
                        )
                    })?;
                    (FormatUtil::new().parseInt(field))
                        .map_err(|m| io::Error::new(io::ErrorKind::InvalidData, number_format(m)))
                };
                let contig = unescape(fields[1])?;
                let start = number(2)?;
                let end = number(3)?;
                if self.region_ids.contains_key(&contig) {
                    return Err(problem(format!(
                        "directive for sequence-region {contig} included more than once."
                    )));
                }
                self.region_ids.insert(contig.clone(), self.regions.len());
                self.regions.push(SequenceRegion::new(contig, start, end));
            }
            Some(Gff3Directive::FLUSH_DIRECTIVE) => self.pending.get_mut().flush(),
            Some(Gff3Directive::FASTA_DIRECTIVE) => self.reached_fasta = true,
            Some(Gff3Directive::VERSION3_DIRECTIVE) => {}
            None => Log::getInstance("Gff3Codec").warn(["ignoring directive ", line]),
        }
        Ok(())
    }
    fn validate(&mut self, f: &Gff3BaseData) -> io::Result<()> {
        let name = f.getContig().unwrap();
        if let Some(&id) = self.region_ids.get(name) {
            let region = &mut self.regions[id];
            if f.getStart() == region.getStart() && f.getEnd() == region.getEnd() {
                let flag = Gff3BaseData::single(f.getAttribute("Is_circular")).map_err(invalid)?;
                region.setCircular(flag.is_some_and(|v| v.eq_ignore_ascii_case("true")));
            }
            let ok = if region.isCircular() {
                region.overlaps(Some(f))
            } else {
                region.contains(Some(f))
            };
            if !ok {
                return Err(problem(format!("feature at {name}:{}-{} not contained in specified sequence region ({name}:{}-{}",f.getStart(),f.getEnd(),region.getStart(),region.getEnd())));
            }
        }
        Ok(())
    }

    /// `canDecode` with the exceptions that Java does not catch there: the scheme of the name has no
    /// provider, or the file has no line.
    pub fn tryCanDecode(&self, path: &str) -> io::Result<bool> {
        // A name that is no URI is a file name here, unless it has the scheme of another provider.
        let path = local_path(path).or_else(|_| IOUtil::getPath(path).map_err(io::Error::other))?;
        // Every other failure is an IOException.
        Self::inspect(&path).unwrap_or(Some(false)).ok_or_else(|| {
            let message =
                r#"Cannot invoke "java.lang.CharSequence.length()" because "this.text" is null"#;
            io::Error::other(SAMException::nullPointer(message))
        })
    }
    /// Inspect a local path or file URI. Compressed GFF3 paths accept gzip
    /// and concatenated BGZF members through the same decoder.
    /// `None` if the file has no line.
    fn inspect(path: &Path) -> io::Result<Option<bool>> {
        let name = path.to_string_lossy();
        if !FileExtensions::GFF3.iter().any(|ext| name.ends_with(*ext)) {
            return Ok(Some(false));
        }
        let file = File::open(path)?;
        let input: Box<dyn Read> = if name.ends_with(".gz") {
            Box::new(GzipReader::from_read(file, Some(path))?.text(8192))
        } else {
            Box::new(file)
        };
        let mut reader = SynchronousLineReader::new(input);
        let Some(mut line) = reader.readLine()? else {
            return Ok(None);
        };
        if Gff3Directive::toDirective(&line) != Some(Gff3Directive::VERSION3_DIRECTIVE) {
            return Ok(Some(false));
        }
        while line.starts_with('#') {
            let Some(next) = reader.readLine()? else {
                return Ok(Some(false));
            };
            line = next;
        }
        let fields: Vec<_> = line.split('\t').collect();
        Ok(Some(
            fields.len() == 9
                && FormatUtil::new().parseInt(fields[3]).is_ok()
                && FormatUtil::new().parseInt(fields[4]).is_ok()
                && matches!(fields[6], "+" | "-" | "." | "?"),
        ))
    }
}

impl FeatureCodec for Gff3Codec {
    type Record = Gff3FeatureImpl;
    type Header = Vec<String>;
    type Source<R: Read> = LineIteratorImpl<SynchronousLineReader<R>>;
    type IndexableSource<R: Read> = AsciiLineReaderIterator<R>;
    fn getFeatureType(&self) -> &'static str {
        "htsjdk.tribble.gff.Gff3Feature"
    }
    fn canDecode(&self, path: &str) -> bool {
        self.tryCanDecode(path).unwrap_or(false)
    }
    fn getTabixFormat(&self) -> Result<TabixFormat, TribbleException> {
        Ok(TabixFormat::GFF)
    }
    fn isDone<S: CodecSource<Self>>(&self, source: &mut S) -> io::Result<bool> {
        let pending = self.pending.borrow();
        Ok(source.sourceDone()? && pending.active.is_empty() && pending.ready.is_empty())
    }
    fn close<S: CodecSource<Self>>(&self, source: &mut S) {
        self.pending.replace(Pending::default());
        source.closeSource();
    }
    fn decodeLoc<S: CodecSource<Self>>(
        &mut self,
        source: &mut S,
    ) -> io::Result<Option<Self::Record>> {
        let depth = std::mem::replace(&mut self.depth, DecodeDepth::SHALLOW);
        let result = source.decodeRecord(self);
        self.depth = depth;
        result
    }
}

impl AsciiFeatureCodec for Gff3Codec {
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<Self::Record>> {
        if self.has_feature(line)? {
            let data = Self::parseLine(line, self.current_line, &self.exclude)?;
            let feature = Gff3FeatureImpl::new(data);
            self.pending.get_mut().active.push_back(feature.clone());
            if self.depth == DecodeDepth::DEEP {
                self.pending.get_mut().link(&feature)?;
            }
            self.validate(feature.getBaseData())?;
            if self.depth == DecodeDepth::SHALLOW {
                self.pending.get_mut().flush();
            }
        }
        Ok(self.pending.get_mut().ready.pop_front())
    }

    fn decodeIterator(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<Option<Self::Record>> {
        if !source.hasNext()? {
            self.current_line = self.current_line.wrapping_add(1);
            let pending = self.pending.get_mut();
            pending.flush();
            return Ok(pending.ready.pop_front());
        }
        self.decodeLine(&source.nextLine()?)
    }
    fn readActualHeader(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> io::Result<Option<Vec<String>>> {
        let mut lines = Vec::new();
        while source.hasNext()? && source.peek()?.is_some_and(|line| line.starts_with('#')) {
            lines.push(source.nextLine()?);
        }
        Ok(Some(lines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        htsjdk::tribble::gff::Gff3Writer,
        throwable::{throwable, Throwable},
    };

    const LINES: [&str; 14] = [
        "##gff-version 3",
        "##sequence-region chr%201 1 900",
        "# a comment",
        "chr 1\tsrc\tgene\t1\t900\t.\t+\t.\tID=g1;Name=a%2Cb+c;Is_circular=true",
        "chr%201\tsrc\tmRNA\t880\t950\t-0.0\t-\t0\tID=t1;Parent=g1; note = x , %20y;note=z",
        "chr2\t.\texon%09\t7\t8\t1.5\t?\t.\t.",
        "###",
        "chr2\t.\texon\t7\t8\t0.001\t.\t2\tParent=t1,g1;k%3D=caf%C3%A9",
        "chr2\t.\texon\t7\t8\t.\t.",
        "chr2\t.\texon\t7\tx\t.\t.\t.\t.",
        "chr2\t.\texon\t7\t8\t.\t.\t.\tID=%4",
        "chr2\t.\texon\t7\t8\t.\t.\t.\tID=a,b",
        ">chr2",
        "ACGT",
    ];

    fn text<T>(result: io::Result<T>) -> Result<T, String> {
        result.map_err(|e| e.to_string())
    }

    /// The class and the message of an exception and of its cause, as Java prints them.
    fn classes(error: &io::Error) -> [String; 2] {
        let text = |e: Option<&dyn Throwable>| {
            e.map_or_else(String::new, |e| {
                format!("{}: {}", e.className(), e.getMessage().unwrap_or_default())
            })
        };
        let e = throwable(error);
        [text(e), text(e.and_then(|e| throwable(e.source()?)))]
    }

    #[test]
    fn a_name_with_the_scheme_of_another_provider_is_an_error() {
        let codec = Gff3Codec::new();
        let error = |name: &str| classes(&codec.tryCanDecode(name).unwrap_err());
        let provider = "java.nio.file.ProviderNotFoundException: Provider \"ab\" not found";
        assert_eq!(error("ab:c.gff3"), [provider, ""]);
        // Another name that is no URI is a file name. An IOException means no.
        for name in ["x y.gff3", "1:b.gff3", "none.gff3", "none.txt"] {
            assert!(!codec.tryCanDecode(name).unwrap(), "{name}");
        }
        let id = std::process::id();
        let path = std::env::temp_dir().join(format!("a file {id}.gff3"));
        let name = path.to_str().unwrap();
        std::fs::write(&path, "##gff-version 3\n1\ts\tt\t1\t8\t.\t+\t.\t.\n").unwrap();
        assert!(codec.tryCanDecode(name).unwrap() && codec.canDecode(name));
        let cut = path.with_extension("gff3.gz");
        std::fs::write(&cut, [31, 139, 8]).unwrap();
        assert!(!codec.tryCanDecode(cut.to_str().unwrap()).unwrap());
        std::fs::remove_file(cut).unwrap();
        std::fs::write(&path, "").unwrap();
        let text = r#"Cannot invoke "java.lang.CharSequence.length()" because "this.text" is null"#;
        let null = format!("java.lang.NullPointerException: {text}");
        assert_eq!(error(name), [null.as_str(), ""]);
        assert!(!codec.canDecode(name));
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn failures_have_the_classes_and_causes_of_java() {
        let failure = |line: &str| {
            classes(&Gff3Codec::parseLine(line, 7, |_| false).expect_err("a damaged line"))
        };
        for (line, input) in [
            ("c\ts\tt\t1x\t8\t.\t+\t.\t.", "For input string: \"1x\""),
            ("c\ts\tt\t1\t\t.\t+\t.\t.", "For input string: \"\""),
            ("c\ts\tt\t1\t8\tz\t+\t.\t.", "For input string: \"z\""),
            ("c\ts\tt\t1\t8\t?\t+\t.\t.", "For input string: \"?\""),
            ("c\ts\tt\t1\t8\t\t+\t.\t.", "empty String"),
            ("c\ts\tt\t1\t8\t.\t+\tp\t.", "For input string: \"p\""),
        ] {
            let expected = [
                format!("htsjdk.tribble.TribbleException: Cannot read integer value for start/end position from line 7.  Line is: {line}"),
                format!("java.lang.NumberFormatException: {input}"),
            ];
            assert_eq!(failure(line), expected);
        }
        for line in [
            "c%4\ts\tt\t1\t8\t.\t+\t.\t.",
            "c\ts\tt\t1\t8\t.\t+\t.\tID=%4",
        ] {
            let text = "java.lang.IllegalArgumentException: URLDecoder: Incomplete trailing escape (%) pattern";
            assert_eq!(failure(line), [text, ""]);
        }
        let mut codec = Gff3Codec::new();
        for (line, text) in [
            (
                "##sequence-region   1 2",
                "java.lang.ArrayIndexOutOfBoundsException: Index 3 out of bounds for length 3",
            ),
            (
                "##sequence-region c 1 2147483648",
                "java.lang.NumberFormatException: For input string: \"2147483648\"",
            ),
        ] {
            assert_eq!(classes(&codec.decodeLine(line).unwrap_err()), [text, ""]);
        }
    }

    #[test]
    fn shallow_records_are_those_of_the_features() {
        let mut codec = Gff3Codec::withDecodeDepth(DecodeDepth::SHALLOW);
        let mut shallow = Gff3Codec::withDecodeDepth(DecodeDepth::SHALLOW);
        let (mut records, mut failures) = (0, 0);
        for line in LINES {
            let expected = text(codec.decodeLine(line)).map(|f| f.map(|f| f.getBaseData().clone()));
            let parse = |number| Gff3Codec::parseLine(line, number, |_| false);
            let record = text(shallow.decodeShallow(line, parse));
            records += usize::from(matches!(record, Ok(Some(_))));
            failures += usize::from(record.is_err());
            assert_eq!(record, expected, "{line}");
            // A feature that fails stays with the codec. HTSJDK gives it back later.
            codec.pending.get_mut().active.clear();
        }
        assert_eq!((records, failures), (4, 4));
        assert_eq!(
            shallow.getCommentsWithLineNumbers(),
            [(3, " a comment".to_owned())]
        );
        assert_eq!(codec.comments, shallow.comments);
        assert!(shallow.getSequenceRegions()[0].isCircular());
    }

    #[test]
    fn the_filter_removes_attributes_after_they_are_parsed() {
        let line = "c\t.\tg\t1\t2\t.\t+\t.\tID=a;note=b;note=c;k=d";
        let record = Gff3Codec::parseLine(line, 1, |key| key == "note").unwrap();
        let keys: Vec<_> = record.getAttributes().iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["ID", "k"]);
        let line = "c\t.\tg\t1\t2\t.\t+\t.\tnote=%4";
        assert!(Gff3Codec::parseLine(line, 1, |_| true).is_err());
    }

    #[test]
    fn a_plus_and_an_escape_are_decoded() {
        let values = |text| Gff3Codec::decodeAttributeValue(text).unwrap();
        assert_eq!(values("a+b, c%2B ,,d e"), ["a b", "c+", "", "d e"]);
        assert_eq!(values("+"), [" "]);
        assert!(Gff3Codec::decodeAttributeValue("a,%4").is_err());
    }

    #[test]
    fn a_line_in_memory_is_the_line_of_the_writer() {
        let mut codec = Gff3Codec::withDecodeDepth(DecodeDepth::SHALLOW);
        for line in &LINES[..8] {
            let Some(feature) = codec.decodeLine(line).unwrap() else {
                continue;
            };
            let mut file = Vec::new();
            let mut writer = Gff3Writer::new(&mut file).unwrap();
            writer.addFeature(&feature).unwrap();
            writer.close().unwrap();
            drop(writer);
            let mut memory = b"##gff-version 3.1.25\n".to_vec();
            let score = |score: f64| {
                use crate::htsjdk::samtools::util::HistogramKey;
                score.histogramText()
            };
            Gff3Writer::encodeFeature(feature.getBaseData(), score, &mut memory);
            assert_eq!(file, memory);
        }
    }

    #[test]
    fn the_hash_is_that_of_the_attributes_that_were_given() {
        let parse = || {
            let line = "c\t.\tg\t1\t2\t.\t+\t.\tID=a;Alias=b,c";
            Gff3Codec::parseLine(line, 1, |_| false).unwrap()
        };
        let (mut changed, first) = (parse(), parse().hashCode());
        assert_eq!(
            first,
            changed.hashCodeWithStrandHash(Strand::POSITIVE.ordinal())
        );
        assert_ne!(first, 0);
        changed.getAliasesMut().unwrap().push("d".to_owned());
        assert_eq!(changed.hashCode(), first);
        assert_ne!(changed, parse());
    }
}
