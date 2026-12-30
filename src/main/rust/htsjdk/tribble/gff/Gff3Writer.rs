//! UTF-8 GFF3 writer with an automatically emitted version directive.
//! Use close to finish the last block of a compressed output file.
#![allow(non_snake_case)]

use super::gff3_codec::DirectiveValue;
use super::{Gff3Directive, Gff3Feature, SequenceRegion};
use crate::htsjdk::samtools::{util::RuntimeIOException, Defaults};
use crate::htsjdk::{
    samtools::util::{BlockCompressedOutputStream, FileExtensions, FormatUtil, HistogramKey},
    tribble::TribbleException,
};
use std::{
    borrow::Cow,
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

trait ManagedOutput: Write {
    fn close(&mut self) -> io::Result<()>;
}
struct OutputWithClose<W, F> {
    stream: W,
    close: F,
}
impl<W: Write, F> Write for OutputWithClose<W, F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.write(bytes)
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
impl<W: Write, F: FnMut(&mut W) -> io::Result<()>> ManagedOutput for OutputWithClose<W, F> {
    fn close(&mut self) -> io::Result<()> {
        (self.close)(&mut self.stream)
    }
}

enum Output<'a> {
    Managed(Box<dyn ManagedOutput + 'a>),
    Plain(Box<dyn Write + 'a>),
    Path(Box<BufWriter<File>>),
    AfterClose {
        compressed: bool,
        tail: Option<Box<dyn Write + 'a>>,
    },
    Compressed(Box<BufWriter<BlockCompressedOutputStream<'a>>>),
}
// Java's BufferedOutputStream remains writable into its own buffer
// after close. The file stays closed and repeated close does not flush
// the new bytes. Lazily reproduce this only for file-backed writers.
struct ClosedFile;
impl Write for ClosedFile {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "ClosedChannelException",
        ))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// A path-backed BGZF file has a second buffer below the compressor.
// Preserve the point of failure for compressible and incompressible data.
struct ClosedBgzf(BlockCompressedOutputStream<'static>);
impl Write for ClosedBgzf {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes).map_err(|e| {
            io::Error::new(
                e.kind(),
                RuntimeIOException::withMessage("Write error in closed BinaryCodec"),
            )
        })?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn closed_path(compressed: bool) -> io::Result<Box<dyn Write>> {
    const CAPACITY: usize = 8192;
    if compressed {
        let sink = BufWriter::with_capacity(Defaults::BUFFER_SIZE as usize, ClosedFile);
        let bgzf = BlockCompressedOutputStream::new(sink, None)?;
        Ok(Box::new(BufWriter::with_capacity(
            CAPACITY,
            ClosedBgzf(bgzf),
        )))
    } else {
        Ok(Box::new(BufWriter::with_capacity(CAPACITY, ClosedFile)))
    }
}

pub struct Gff3Writer<'a> {
    out: Option<Output<'a>>,
}

// These native payloads represent unchecked HTSJDK exceptions. Java
// catches IOException at the three wrapping sites and leaves them intact.
#[cold]
fn unchecked(error: &io::Error) -> bool {
    use crate::htsjdk::samtools::{
        cram::CRAMException,
        util::{
            htsget::HtsgetMalformedResponseException, RuntimeEOFException, RuntimeScriptException,
        },
        FileTruncatedException, SAMException, SAMFormatException,
    };
    error.get_ref().is_some_and(|e| {
        e.is::<RuntimeIOException>()
            || e.is::<RuntimeEOFException>()
            || e.is::<TribbleException>()
            || e.is::<SAMException>()
            || e.is::<SAMFormatException>()
            || e.is::<FileTruncatedException>()
            || e.is::<CRAMException>()
            || e.is::<RuntimeScriptException>()
            || e.is::<HtsgetMalformedResponseException>()
    })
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
            Self::initialize(Output::Path(Box::new(BufWriter::new(File::create(path)?))))
        }
    }
}
impl<'a> Gff3Writer<'a> {
    pub fn new(stream: impl Write + 'a) -> io::Result<Self> {
        Self::initialize(Output::Plain(Box::new(stream)))
    }

    /// Supply the close behavior of a custom Java-style output stream.
    /// Every explicit close reaches the callback, even after a successful
    /// close or an error. The stream decides whether later writes succeed.
    /// The writer does not implicitly flush before the callback.
    pub fn withClose<W, F>(stream: W, close: F) -> io::Result<Self>
    where
        W: Write + 'a,
        F: FnMut(&mut W) -> io::Result<()> + 'a,
    {
        Self::initialize(Output::Managed(Box::new(OutputWithClose { stream, close })))
    }

    fn initialize(out: Output<'a>) -> io::Result<Self> {
        let mut writer = Self { out: Some(out) };
        writer
            .line(
                &Gff3Directive::VERSION3_DIRECTIVE
                    .encode(Some(DirectiveValue::Version("3.1.25")))
                    .map_err(io::Error::other)?,
            )
            .map_err(|e| {
                if unchecked(&e) {
                    return e;
                }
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
            Some(Output::Managed(out)) => Ok(out.as_mut()),
            Some(Output::Path(out)) => Ok(out.as_mut()),
            Some(Output::AfterClose { compressed, tail }) => {
                if tail.is_none() {
                    *tail = Some(closed_path(*compressed)?);
                }
                tail.as_deref_mut()
                    .ok_or_else(|| io::Error::other("Missing closed path buffer"))
            }
            Some(Output::Compressed(out)) => Ok(out.as_mut()),
            None => Err(io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed")),
        }
    }
    fn write_string(&mut self, value: &str) -> io::Result<()> {
        // OutputStream.write(byte[]) observes empty strings, including errors.
        // Write::write_all skips the underlying write for an empty slice.
        if value.is_empty() {
            self.output()?.write(&[]).map(|_| ())
        } else {
            self.output()?.write_all(value.as_bytes())
        }
    }
    fn line(&mut self, line: &str) -> io::Result<()> {
        self.write_string(line)?;
        self.output()?.write_all(b"\n")
    }
    fn text(&mut self, text: &str) -> io::Result<()> {
        self.write_string(text).map_err(|e| {
            if unchecked(&e) {
                return e;
            }
            io::Error::new(
                e.kind(),
                TribbleException::withMessageAndCause(
                    format!("Error writing out string {text}"),
                    e,
                ),
            )
        })
    }

    /// Java URLEncoder escapes all UTF-8 bytes outside its form-safe set.
    /// GFF3 leaves spaces intact and escapes a literal plus as %2B.
    pub fn encodeString(value: &str) -> String {
        Self::escaped(value).into_owned()
    }

    // Most field and attribute strings can be emitted as borrowed UTF-8.
    // A non-ASCII character always starts with a byte requiring an escape.
    fn escaped(value: &str) -> Cow<'_, str> {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let safe =
            |b: u8| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'-' | b'_' | b'*');
        let Some(first) = value.bytes().position(|b| !safe(b)) else {
            return Cow::Borrowed(value);
        };
        let mut result = String::with_capacity(value.len() + 2);
        result.push_str(&value[..first]);
        for b in value[first..].bytes() {
            if safe(b) {
                result.push(char::from(b));
            } else {
                result.push('%');
                result.push(char::from(HEX[usize::from(b >> 4)]));
                result.push(char::from(HEX[usize::from(b & 15)]));
            }
        }
        Cow::Owned(result)
    }
    pub fn escapeString(&self, value: &str) -> String {
        Self::encodeString(value)
    }
    pub fn writeAttributes(&mut self, attributes: &[(String, Vec<String>)]) -> io::Result<()> {
        if attributes.is_empty() {
            return self.output()?.write_all(b".");
        }
        for (i, (key, values)) in attributes.iter().enumerate() {
            if i != 0 {
                self.output()?.write_all(b";")?;
            }
            self.writeKeyValuePair(key, values)?;
        }
        Ok(())
    }
    pub fn writeKeyValuePair(&mut self, key: &str, values: &[String]) -> io::Result<()> {
        self.text(key)?;
        let delimiter_error = |e: io::Error| {
            if unchecked(&e) {
                return e;
            }
            io::Error::new(
                e.kind(),
                TribbleException::new(format!(
                    "error writing out key value pair {key} [{}]",
                    values.join(", ")
                )),
            )
        };
        self.output()?.write_all(b"=").map_err(&delimiter_error)?;
        for (i, value) in values.iter().enumerate() {
            if i != 0 {
                self.output()?.write_all(b",").map_err(&delimiter_error)?;
            }
            self.text(&Self::escaped(value))?;
        }
        Ok(())
    }

    pub fn addFeature<F: Gff3Feature + ?Sized>(&mut self, feature: &F) -> io::Result<()> {
        let contig = feature
            .getContig()
            .ok_or_else(|| problem("Feature has no contig"))?;
        // A caller can provide a feature with observable accessors. Java
        // evaluates the eight arguments from left to right before writing.
        let contig = Self::escaped(contig);
        let source = Self::escaped(feature.getSource());
        let kind = Self::escaped(feature.getType());
        let (mut start_buf, mut end_buf, mut phase_buf) = ([0; 11], [0; 11], [0; 11]);
        let start = Self::decimal(feature.getStart(), &mut start_buf);
        let end = Self::decimal(feature.getEnd(), &mut end_buf);
        let score_text;
        let score = if feature.getScore() < 0.0 {
            "."
        } else {
            score_text = Self::score_text(feature.getScore());
            score_text.as_str()
        };
        let strand = feature.getStrand().encode();
        let phase = if feature.getPhase() < 0 {
            "."
        } else {
            Self::decimal(feature.getPhase(), &mut phase_buf)
        };
        let fields = [
            contig.as_ref(),
            source.as_ref(),
            kind.as_ref(),
            start,
            end,
            score,
            strand,
            phase,
        ];
        for field in fields {
            self.text(field)?;
            self.output()?.write_all(b"\t")?;
        }
        self.writeAttributes(feature.getAttributes())?;
        self.output()?.write_all(b"\n")
    }

    // A signed 32-bit field occupies at most 11 bytes, including the sign.
    fn decimal(value: i32, buf: &mut [u8; 11]) -> &str {
        let mut digits = value.unsigned_abs();
        let mut index = buf.len();
        loop {
            index -= 1;
            buf[index] = b'0' + (digits % 10) as u8;
            digits /= 10;
            if digits == 0 {
                break;
            }
        }
        if value < 0 {
            index -= 1;
            buf[index] = b'-';
        }
        std::str::from_utf8(&buf[index..]).expect("ASCII decimal digits")
    }

    fn score_text(value: f64) -> String {
        if value.is_finite() && value.abs() >= (1u64 << 33) as f64 {
            // FormatUtil already reproduces the JDK 17 large-value digits.
            // GFF3 writes those same digits in Double.toString notation.
            let mut digits = FormatUtil::new().formatDouble(value.abs());
            let places = digits.find('.').unwrap_or(digits.len());
            digits.retain(|c| c != '.');
            let tail = digits[1..].trim_end_matches('0');
            format!(
                "{}{}.{}E{}",
                if value.is_sign_negative() { "-" } else { "" },
                &digits[..1],
                if tail.is_empty() { "0" } else { tail },
                places - 1
            )
        } else {
            value.histogramText()
        }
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
        if directive == Gff3Directive::VERSION3_DIRECTIVE {
            return Err(problem(
                "VERSION3_DIRECTIVE is automatically added and should not be added manually.",
            ));
        }
        let line = directive
            .encode(region.into().map(DirectiveValue::Region))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        self.line(&line)
    }
    pub fn addComment(&mut self, comment: &str) -> io::Result<()> {
        self.output()?.write_all(b"#")?;
        self.line(comment)
    }
    pub fn close(&mut self) -> io::Result<()> {
        if let Some(output) = self.out.as_mut() {
            self.out = match output {
                Output::Managed(out) => return out.close(),
                Output::Plain(out) => {
                    out.flush()?;
                    None
                }
                Output::Path(out) => {
                    out.flush()?;
                    Some(Output::AfterClose {
                        compressed: false,
                        tail: None,
                    })
                }
                Output::Compressed(out) => {
                    out.flush()?;
                    out.get_mut().close()?;
                    Some(Output::AfterClose {
                        compressed: true,
                        tail: None,
                    })
                }
                Output::AfterClose { .. } => return Ok(()),
            };
        }
        Ok(())
    }
}
