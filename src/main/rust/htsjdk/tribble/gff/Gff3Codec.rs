//! GFF3 decoding with deferred relationship resolution. Deep mode queues
//! features until a flush directive or EOF. Location decoding always uses
//! shallow mode, so the input advances by at most one line.
#![allow(non_snake_case, non_camel_case_types)]

use super::{Gff3BaseData, Gff3Constants as Keys, Gff3Feature, Gff3FeatureImpl, SequenceRegion};
use crate::htsjdk::{
    samtools::util::{decode_utf8, FileExtensions, FormatUtil, Locatable, StringUtil},
    tribble::{
        annotation::Strand,
        index::tabix::TabixFormat,
        readers::{AsciiLineReaderIterator, LineIterator, LineIteratorImpl, SynchronousLineReader},
        util::local_path,
        AsciiFeatureCodec, CodecSource, FeatureCodec, TribbleException,
    },
};
use flate2::read::MultiGzDecoder;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    fmt,
    fs::File,
    io::{self, Read},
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
// Directive.encode takes an Object in Java. The built-in writer supplies
// only version strings, sequence regions or null.
pub(super) enum DirectiveValue<'a> {
    Version(&'a str),
    Region(&'a SequenceRegion),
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
                // Java matches \s+.+ here. CR and LF are legal in the leading
                // whitespace only. The dot still needs at least one character.
                let valid_name = match name.rfind(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}']) {
                    Some(i) => {
                        let (prefix, end) = name.split_at(i);
                        matches!(end.as_bytes()[0], b'\r' | b'\n')
                            && end.len() > 1
                            && prefix.chars().all(java_space)
                    }
                    None => name.len() > 1,
                };
                (valid_name && digits(start) && digits(end))
                    .then_some(Self::SEQUENCE_REGION_DIRECTIVE)
            }
        }
    }
    pub(super) fn encode(
        self,
        value: Option<DirectiveValue<'_>>,
    ) -> Result<String, TribbleException> {
        use DirectiveValue::{Region, Version};
        match (self, value) {
            (Self::FLUSH_DIRECTIVE, _) => Ok("###".to_owned()),
            (Self::FASTA_DIRECTIVE, _) => Ok("##FASTA".to_owned()),
            (_, None) => Err(TribbleException::new(format!(
                "Cannot encode null in {self}"
            ))),
            (Self::VERSION3_DIRECTIVE, Some(Version(v))) => {
                let line = format!("##gff-version {v}");
                if Self::toDirective(&line) == Some(self) {
                    Ok(line)
                } else {
                    Err(TribbleException::new(format!(
                        "Version {v} is not a valid version"
                    )))
                }
            }
            (Self::SEQUENCE_REGION_DIRECTIVE, Some(Region(r))) => Ok(format!(
                "##sequence-region {} {} {}",
                super::Gff3Writer::encodeString(r.getContig().unwrap()),
                r.getStart(),
                r.getEnd()
            )),
            (_, Some(other)) => {
                let class = match other {
                    Version(_) => "java.lang.String",
                    Region(_) => "htsjdk.tribble.gff.SequenceRegion",
                };
                Err(TribbleException::new(format!(
                    "Cannot encode object of type class {class} in {self}"
                )))
            }
        }
    }
}

fn java_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}
fn trim(s: &str) -> &str {
    s.trim_matches(|c| c <= ' ')
}
fn invalid(error: TribbleException) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}
fn problem(message: impl Into<String>) -> io::Error {
    invalid(TribbleException::new(message))
}

// URLDecoder consumes each uninterrupted run of percent escapes as one
// UTF-8 byte string. A literal plus is decoded to a space.
fn unescape(value: &str) -> io::Result<String> {
    let mut result = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '+' => result.push(' '),
            '%' => {
                let mut bytes = Vec::new();
                loop {
                    let incomplete =
                        || problem("URLDecoder: Incomplete trailing escape (%) pattern");
                    let invalid_pair = |index, pair: String| {
                        problem(format!("URLDecoder: Illegal hex characters in escape (%) pattern - Error at index {index} in: \"{pair}\""))
                    };
                    // URLDecoder parses exactly two UTF-16 code units through
                    // Integer.parseInt, including a leading sign and BMP digits.
                    let a = chars.next().ok_or_else(incomplete)?;
                    if a.len_utf16() == 2 {
                        return Err(invalid_pair(0, a.to_string()));
                    }
                    let b = chars.next().ok_or_else(incomplete)?;
                    let bad = |index| {
                        invalid_pair(
                            index,
                            format!("{a}{}", if b.len_utf16() == 2 { '?' } else { b }),
                        )
                    };
                    let high = match a {
                        '+' | '-' => 0,
                        _ => StringUtil::fromHexDigit(a).map_err(|_| bad(0))?,
                    };
                    let low = StringUtil::fromHexDigit(b).map_err(|_| bad(1))?;
                    if a == '-' && low != 0 {
                        return Err(problem("URLDecoder: Illegal hex characters in escape (%) pattern - negative value"));
                    }
                    bytes.push((high << 4) | low);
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
            if !feature.present_in(waiting).map_err(invalid)? {
                waiting.push(feature.clone());
            }
        }
        if let Some(id) = feature.getID() {
            let partners = self.by_id.entry(id.to_owned()).or_default();
            for partner in partners.iter() {
                feature.addCoFeature(partner).map_err(invalid)?;
            }
            if !feature.present_in(partners).map_err(invalid)? {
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
        value
            .split(Keys::VALUE_DELIMITER)
            .map(|part| unescape(trim(part)))
            .collect()
    }
    fn parse_attributes(&self, text: &str) -> io::Result<Vec<(String, Vec<String>)>> {
        let mut attributes = Vec::new();
        if text != "." {
            for field in text.split(Keys::ATTRIBUTE_DELIMITER) {
                let mut parts = field.split(Keys::KEY_VALUE_SEPARATOR);
                let key = parts.next().unwrap();
                let Some(value) = parts.next().filter(|_| parts.next().is_none()) else {
                    return Err(problem(format!("Attribute string {text} is invalid")));
                };
                let key = unescape(trim(key))?;
                let values = Self::decodeAttributeValue(trim(value))?;
                if let Some((_, previous)) = attributes.iter_mut().find(|(k, _)| k == &key) {
                    *previous = values;
                } else {
                    attributes.push((key, values));
                }
            }
            attributes.retain(|(key, _)| !(self.exclude)(key));
        }
        Ok(attributes)
    }
    fn parse_line(&self, line: &str) -> io::Result<Gff3FeatureImpl> {
        let fields: Vec<_> = line.split(Keys::FIELD_DELIMITER).collect();
        if fields.len() != 9 {
            return Err(problem(format!("Found an invalid number of columns in the given Gff3 file at line + {} - Given: {} Expected: 9 : {line}",self.current_line,fields.len())));
        }
        let contig = unescape(fields[0])?;
        let source = unescape(fields[1])?;
        let kind = unescape(fields[2])?;
        let parser = FormatUtil::new();
        let bad_number = |_: String| {
            problem(format!(
                "Cannot read integer value for start/end position from line {}.  Line is: {line}",
                self.current_line
            ))
        };
        let start = parser.parseInt(fields[3]).map_err(bad_number)?;
        let end = parser.parseInt(fields[4]).map_err(bad_number)?;
        let score = match fields[5] {
            "." => -1.0,
            "?" | "-?" => return Err(bad_number(String::new())),
            token => parser.parseDouble(token).map_err(bad_number)?,
        };
        let phase = if fields[7] == "." {
            -1
        } else {
            parser.parseInt(fields[7]).map_err(bad_number)?
        };
        let strand = Strand::decode(fields[6]);
        let attributes = self.parse_attributes(fields[8])?;
        Gff3FeatureImpl::withFields(
            contig, source, kind, start, end, score, strand, phase, attributes,
        )
        .map_err(invalid)
    }
    fn directive(&mut self, line: &str) -> io::Result<()> {
        match Gff3Directive::toDirective(line) {
            Some(Gff3Directive::SEQUENCE_REGION_DIRECTIVE) => {
                let fields: Vec<_> = line.split(java_space).filter(|s| !s.is_empty()).collect();
                if fields.len() < 4 {
                    return Err(problem(format!(
                        "Index 3 out of bounds for length {}",
                        fields.len()
                    )));
                }
                let contig = unescape(fields[1])?;
                let start = FormatUtil::new().parseInt(fields[2]).map_err(problem)?;
                let end = FormatUtil::new().parseInt(fields[3]).map_err(problem)?;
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
            Some(Gff3Directive::VERSION3_DIRECTIVE) | None => {}
        }
        Ok(())
    }
    fn validate(&mut self, f: &Gff3FeatureImpl) -> io::Result<()> {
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

    /// Inspect a local path or file URI. Compressed GFF3 paths accept gzip
    /// and concatenated BGZF members through the same decoder.
    fn inspect(path: &str) -> io::Result<bool> {
        let path = local_path(path)?;
        let name = path.to_string_lossy();
        if !FileExtensions::GFF3.iter().any(|ext| name.ends_with(*ext)) {
            return Ok(false);
        }
        let file = File::open(&path)?;
        let input: Box<dyn Read> = if name.ends_with(".gz") {
            Box::new(MultiGzDecoder::new(file))
        } else {
            Box::new(file)
        };
        let mut reader = SynchronousLineReader::new(input);
        let Some(mut line) = reader.readLine()? else {
            return Ok(false);
        };
        if Gff3Directive::toDirective(&line) != Some(Gff3Directive::VERSION3_DIRECTIVE) {
            return Ok(false);
        }
        while line.starts_with('#') {
            let Some(next) = reader.readLine()? else {
                return Ok(false);
            };
            line = next;
        }
        let fields: Vec<_> = line.split('\t').collect();
        Ok(fields.len() == 9
            && FormatUtil::new().parseInt(fields[3]).is_ok()
            && FormatUtil::new().parseInt(fields[4]).is_ok()
            && matches!(fields[6], "+" | "-" | "." | "?"))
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
        Self::inspect(path).unwrap_or(false)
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
            let feature = self.parse_line(line)?;
            self.pending.get_mut().active.push_back(feature.clone());
            if self.depth == DecodeDepth::DEEP {
                self.pending.get_mut().link(&feature)?;
            }
            self.validate(&feature)?;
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
