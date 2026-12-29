//! UTF-8 GFF3 writer with an automatically emitted version directive.
//! Use close to finish the last block of a compressed output file.
#![allow(non_snake_case)]

use super::{Gff3BaseData, Gff3Directive, Gff3Feature, SequenceRegion};
use crate::htsjdk::{
    samtools::util::{BlockCompressedOutputStream, FileExtensions, HistogramKey, Locatable},
    tribble::TribbleException,
};
use std::{
    borrow::Cow,
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

/// Where the parts of a line go: to the stream of a writer, or to memory.
trait Parts {
    fn text(&mut self, text: &str) -> io::Result<()>;
    fn mark(&mut self, mark: u8) -> io::Result<()>;
}
impl Parts for Vec<u8> {
    fn text(&mut self, text: &str) -> io::Result<()> {
        self.extend_from_slice(text.as_bytes());
        Ok(())
    }
    fn mark(&mut self, mark: u8) -> io::Result<()> {
        self.push(mark);
        Ok(())
    }
}

enum Output<'a> {
    Plain(Box<dyn Write + 'a>),
    Compressed(Box<BufWriter<BlockCompressedOutputStream<'a>>>),
}
pub struct Gff3Writer<'a> {
    out: Option<Output<'a>>,
}

fn problem(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, TribbleException::new(message))
}

impl Gff3Writer<'static> {
    pub fn fromPath(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let name = path.to_string_lossy();
        if !FileExtensions::GFF3.iter().any(|ext| name.ends_with(*ext)) {
            return Err(problem(format!(
                "File {name} does not have extension consistent with gff3"
            )));
        }
        if name.ends_with(".gz") {
            let stream = BlockCompressedOutputStream::create(path)?;
            Self::initialize(Output::Compressed(Box::new(BufWriter::new(stream))))
        } else {
            Self::new(BufWriter::new(File::create(path)?))
        }
    }
}
impl Parts for Gff3Writer<'_> {
    fn text(&mut self, text: &str) -> io::Result<()> {
        self.output()?.write_all(text.as_bytes()).map_err(|e| {
            io::Error::new(
                e.kind(),
                TribbleException::withMessageAndCause(
                    format!("Error writing out string {text}"),
                    e,
                ),
            )
        })
    }
    fn mark(&mut self, mark: u8) -> io::Result<()> {
        self.output()?.write_all(&[mark])
    }
}
impl<'a> Gff3Writer<'a> {
    pub fn new(stream: impl Write + 'a) -> io::Result<Self> {
        Self::initialize(Output::Plain(Box::new(stream)))
    }

    fn initialize(out: Output<'a>) -> io::Result<Self> {
        let mut writer = Self { out: Some(out) };
        writer.line("##gff-version 3.1.25").map_err(|e| {
            io::Error::new(
                e.kind(),
                TribbleException::withMessageAndCause("Error writing version directive", e),
            )
        })?;
        Ok(writer)
    }
    fn output(&mut self) -> io::Result<&mut (dyn Write + 'a)> {
        match self.out.as_mut() {
            Some(Output::Plain(out)) => Ok(out.as_mut()),
            Some(Output::Compressed(out)) => Ok(out.as_mut()),
            None => Err(io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed")),
        }
    }
    fn line(&mut self, line: &str) -> io::Result<()> {
        self.output()?.write_all(line.as_bytes())?;
        self.output()?.write_all(b"\n")
    }
    /// Java URLEncoder escapes all UTF-8 bytes outside its form-safe set.
    /// GFF3 leaves spaces intact and escapes a literal plus as %2B.
    pub fn encodeString(value: &str) -> String {
        encode(value).into_owned()
    }
    pub fn escapeString(&self, value: &str) -> String {
        Self::encodeString(value)
    }
    pub fn writeAttributes(&mut self, attributes: &[(String, Vec<String>)]) -> io::Result<()> {
        write_attributes(self, attributes)
    }
    pub fn writeKeyValuePair(&mut self, key: &str, values: &[String]) -> io::Result<()> {
        write_key_value_pair(self, key, values)
    }

    pub fn addFeature<F: Gff3Feature + ?Sized>(&mut self, feature: &F) -> io::Result<()> {
        write_feature(self, feature.getBaseData(), |score| score.histogramText())
    }
    /// Append the line that [`Self::addFeature`] writes. `score` gives the text of a score that is
    /// not negative.
    pub fn encodeFeature(
        feature: &Gff3BaseData,
        score: impl Fn(f64) -> String,
        line: &mut Vec<u8>,
    ) {
        write_feature(line, feature, score).expect("memory takes every line")
    }

    pub fn addDirective(&mut self, directive: Gff3Directive) -> io::Result<()> {
        self.addDirectiveWithRegion(directive, None)
    }
    /// The sequence-region directive is the only user-supplied directive
    /// that consumes a value. Other directives take no argument.
    pub fn addDirectiveWithRegion<'r>(
        &mut self,
        directive: Gff3Directive,
        region: impl Into<Option<&'r SequenceRegion>>,
    ) -> io::Result<()> {
        match directive {
            Gff3Directive::VERSION3_DIRECTIVE => Err(problem(
                "VERSION3_DIRECTIVE is automatically added and should not be added manually.",
            )),
            Gff3Directive::SEQUENCE_REGION_DIRECTIVE => {
                let region = region
                    .into()
                    .ok_or_else(|| problem("Cannot encode null in SEQUENCE_REGION_DIRECTIVE"))?;
                self.line(&format!(
                    "##sequence-region {} {} {}",
                    Self::encodeString(region.getContig().unwrap()),
                    region.getStart(),
                    region.getEnd()
                ))
            }
            Gff3Directive::FLUSH_DIRECTIVE => self.line("###"),
            Gff3Directive::FASTA_DIRECTIVE => self.line("##FASTA"),
        }
    }
    pub fn addComment(&mut self, comment: &str) -> io::Result<()> {
        self.output()?.write_all(b"#")?;
        self.line(comment)
    }
    pub fn close(&mut self) -> io::Result<()> {
        if let Some(output) = self.out.as_mut() {
            match output {
                Output::Plain(out) => out.flush()?,
                Output::Compressed(out) => {
                    out.flush()?;
                    out.get_mut().close()?;
                }
            }
            self.out = None;
        }
        Ok(())
    }
}

fn encode(value: &str) -> Cow<'_, str> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let plain = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'-' | b'_' | b'*');
    if value.as_bytes().iter().all(plain) {
        return Cow::Borrowed(value);
    }
    let mut encoded = String::with_capacity(3 * value.len());
    for b in value.bytes() {
        if plain(&b) {
            encoded.push(char::from(b));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[(b >> 4) as usize]));
            encoded.push(char::from(HEX[(b & 15) as usize]));
        }
    }
    Cow::Owned(encoded)
}

fn write_first_eight_fields(
    out: &mut impl Parts,
    feature: &Gff3BaseData,
    score: impl Fn(f64) -> String,
) -> io::Result<()> {
    let contig = feature
        .getContig()
        .ok_or_else(|| problem("Feature has no contig"))?;
    for name in [contig, feature.getSource(), feature.getType()] {
        out.text(&encode(name))?;
        out.mark(b'\t')?;
    }
    for place in [feature.getStart(), feature.getEnd()] {
        out.text(&place.to_string())?;
        out.mark(b'\t')?;
    }
    if feature.getScore() < 0.0 {
        out.text(".")?;
    } else {
        out.text(&score(feature.getScore()))?;
    }
    out.mark(b'\t')?;
    out.text(feature.getStrand().encode())?;
    out.mark(b'\t')?;
    if feature.getPhase() < 0 {
        out.text(".")?;
    } else {
        out.text(&feature.getPhase().to_string())?;
    }
    out.mark(b'\t')
}

fn write_attributes(out: &mut impl Parts, attributes: &[(String, Vec<String>)]) -> io::Result<()> {
    if attributes.is_empty() {
        return out.mark(b'.');
    }
    for (i, (key, values)) in attributes.iter().enumerate() {
        if i != 0 {
            out.mark(b';')?;
        }
        write_key_value_pair(out, key, values)?;
    }
    Ok(())
}

fn write_key_value_pair(out: &mut impl Parts, key: &str, values: &[String]) -> io::Result<()> {
    out.text(key)?;
    let delimiter_error = |e: io::Error| {
        io::Error::new(
            e.kind(),
            TribbleException::new(format!(
                "error writing out key value pair {key} [{}]",
                values.join(", ")
            )),
        )
    };
    out.mark(b'=').map_err(delimiter_error)?;
    for (i, value) in values.iter().enumerate() {
        if i != 0 {
            out.mark(b',').map_err(delimiter_error)?;
        }
        out.text(&encode(value))?;
    }
    Ok(())
}

fn write_feature(
    out: &mut impl Parts,
    feature: &Gff3BaseData,
    score: impl Fn(f64) -> String,
) -> io::Result<()> {
    write_first_eight_fields(out, feature, score)?;
    write_attributes(out, feature.getAttributes())?;
    out.mark(b'\n')
}
