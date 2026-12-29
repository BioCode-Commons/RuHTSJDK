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

//! Local SAM, BAM and CRAM output selection. A returned writer must be
//! explicitly closed to finalize its index and checksum and to observe
//! failures from the asynchronous worker. Owned SAM and BAM stream overloads
//! support asynchronous output. Borrowed overloads are synchronous.
#![allow(non_snake_case)]

use super::{
    cram::{
        r#ref::{CRAMReferenceSource, ReferenceSource},
        structure::CRAMEncodingStrategy,
    },
    util::{
        zip::DeflaterFactory, BlockCompressedOutputStream as Bgzf,
        BlockCompressedStreamConstants as BgzfConstants, BufferedFile, IOUtil, Log,
        Md5CalculatingOutputStream, ProgressLoggerInterface, RuntimeIOException, SortingError,
    },
    AsyncSAMFileWriter, BAMFileWriter, CRAMFileWriter, Defaults, SAMException, SAMFileHeader,
    SAMFileWriter, SAMFileWriterImpl, SAMRecord, SAMRecordError, SAMTextWriter, SAMWriterError,
    SAMWriterSink, SamFlagField, SamInputResource, SamReaderType as Format, SortOrder,
};
use std::{
    cell::RefCell,
    fmt,
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

type Result<T> = std::result::Result<T, SAMWriterError>;
static CREATE_MD5: AtomicBool = AtomicBool::new(Defaults::CREATE_MD5);
static CREATE_INDEX: AtomicBool = AtomicBool::new(Defaults::CREATE_INDEX);

fn extension(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}
fn uri(path: &Path) -> String {
    SamInputResource::ofPath(path).data().asUrl().map_or_else(
        || path.display().to_string(),
        |s| s.replacen("file:", "file://", 1),
    )
}
fn log() -> Log {
    Log::getInstance("SAMFileWriterFactory")
}
/// Say that a side file of an output is left out.
fn warn_no_regular_file(product: &str, format: &str, path: &Path) {
    log().warn([format!(
        "Cannot create {product} for {format} because output file is not a regular file: {}",
        uri(path)
    )]);
}
fn argument(message: &str) -> SAMWriterError {
    SAMRecordError::IllegalArgument(message.to_owned()).into()
}
fn reference_error(error: SAMException) -> SAMWriterError {
    SAMWriterError::Io(io::Error::other(error))
}
fn create(path: &Path, context: &str) -> Result<File> {
    File::create(path).map_err(|error| {
        let message = format!("{context}{}", uri(path));
        let error = RuntimeIOException::withMessageAndCause(message, IOUtil::unopened(path)(error));
        SAMWriterError::Sorting(SortingError::RuntimeIOException(io::Error::other(error)))
    })
}

type Output = Box<dyn Write>;
#[derive(Clone)]
struct Digest(Rc<RefCell<Md5CalculatingOutputStream<Output>>>);
impl Write for Digest {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        Write::write(&mut *self.0.borrow_mut(), bytes)
    }
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.borrow_mut().write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.borrow_mut().flush()
    }
}

/// The factory owns the optional digest sink until the format writer has
/// emitted all final bytes, including the BGZF or CRAM terminator.
pub struct FactorySAMFileWriter<'a> {
    inner: Box<dyn SAMFileWriter + 'a>,
    digest: Option<Digest>,
    format: Format,
    asynchronous: bool,
    worker_closed: bool,
    shared_header: Option<Arc<SAMFileHeader>>,
}
impl<'a> FactorySAMFileWriter<'a> {
    fn new(writer: impl SAMFileWriter + 'a, format: Format) -> Self {
        Self {
            inner: Box::new(writer),
            digest: None,
            format,
            asynchronous: false,
            worker_closed: false,
            shared_header: None,
        }
    }
    pub fn getFormat(&self) -> Format {
        self.format
    }
    pub fn isAsynchronous(&self) -> bool {
        self.asynchronous
    }
    pub fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        self.shared_header
            .as_deref()
            .or_else(|| self.inner.getFileHeader())
    }
    pub fn addAlignment(&mut self, alignment: SAMRecord) -> Result<()> {
        self.inner.addAlignment(alignment)
    }
    pub fn setProgressLogger(&mut self, progress: Option<Box<dyn ProgressLoggerInterface + Send>>) {
        self.inner.setProgressLogger(progress)
    }
    pub fn setSortOrderChecking(&mut self, check: bool) -> Result<()> {
        // AsyncSAMFileWriter delegates this setting to SAMFileWriterImpl
        // even after close. Once the worker has exited there are no more
        // alignments to check, and the setter still succeeds.
        if self.worker_closed {
            return Ok(());
        }
        self.inner.setSortOrderChecking(check)
    }
    pub fn close(&mut self) -> Result<()> {
        // A second close must not publish a digest after the first failed.
        let digest = self.digest.take();
        self.inner.close()?;
        self.worker_closed = self.asynchronous;
        if let Some(digest) = digest {
            // SAM wraps the underlying exception's full description.
            digest
                .0
                .borrow_mut()
                .close_with_context(self.format == Format::SAM_TYPE)?;
        }
        Ok(())
    }
}
impl SAMFileWriter for FactorySAMFileWriter<'_> {
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        Self::getFileHeader(self)
    }
    fn addAlignment(&mut self, alignment: SAMRecord) -> Result<()> {
        Self::addAlignment(self, alignment)
    }
    fn addAlignmentShared(&mut self, alignment: &Rc<RefCell<SAMRecord>>) -> Result<()> {
        self.inner.addAlignmentShared(alignment)
    }
    fn setProgressLogger(&mut self, progress: Option<Box<dyn ProgressLoggerInterface + Send>>) {
        Self::setProgressLogger(self, progress)
    }
    fn setSortOrderChecking(&mut self, check: bool) -> Result<()> {
        Self::setSortOrderChecking(self, check)
    }
    fn settle(&mut self) -> Result<()> {
        self.inner.settle()
    }
    fn close(&mut self) -> Result<()> {
        Self::close(self)
    }
}

#[derive(Clone, Debug)]
struct Settings {
    create_index: bool,
    md5: bool,
    asynchronous: bool,
    queue: i32,
    buffer: i32,
    temp: Option<PathBuf>,
    level: i32,
    flags: SamFlagField,
    limit: Option<i32>,
    deflater: DeflaterFactory,
    strategy: CRAMEncodingStrategy,
}

#[derive(Debug)]
pub struct SAMFileWriterFactory(Settings);
impl Default for SAMFileWriterFactory {
    fn default() -> Self {
        Self::new()
    }
}
impl Clone for SAMFileWriterFactory {
    fn clone(&self) -> Self {
        // The upstream copy constructor intentionally leaves these two
        // fields at their initializer values.
        let mut copy = self.0.clone();
        copy.flags = SamFlagField::NONE;
        copy.deflater = Bgzf::getDefaultDeflaterFactory();
        Self(copy)
    }
}
impl fmt::Display for SAMFileWriterFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = &self.0;
        let tmp = s
            .temp
            .as_deref()
            .map_or_else(|| "null".into(), |p| p.display().to_string());
        let limit = s.limit.map_or_else(|| "null".into(), |n| n.to_string());
        write!(f,"SAMFileWriterFactory [createIndex={}, createMd5File={}, useAsyncIo={}, asyncOutputBufferSize={}, bufferSize={}, tmpDir={tmp}, compressionLevel={}, maxRecordsInRam={limit}]",s.create_index,s.md5,s.asynchronous,s.queue,s.buffer,s.level)
    }
}
impl SAMFileWriterFactory {
    pub fn new() -> Self {
        Self(Settings {
            create_index: Self::getDefaultCreateIndexWhileWriting(),
            md5: Self::getDefaultCreateMd5File(),
            asynchronous: Defaults::USE_ASYNC_IO_WRITE_FOR_SAMTOOLS,
            queue: AsyncSAMFileWriter::DEFAULT_QUEUE_SIZE,
            buffer: Defaults::BUFFER_SIZE,
            temp: None,
            level: Bgzf::getDefaultCompressionLevel(),
            flags: SamFlagField::NONE,
            limit: None,
            deflater: Bgzf::getDefaultDeflaterFactory(),
            strategy: CRAMEncodingStrategy::new(),
        })
    }
    /// For a private file that nobody looks at before it is closed. There is nothing to opt in
    /// to: the pool compresses the blocks of every long BAM file, in their order.
    pub fn setOrderedBamWorkers(&mut self, _workers: usize) -> &mut Self {
        self
    }
    pub fn copyOf<'a>(other: impl Into<Option<&'a Self>>) -> Result<Self> {
        other
            .into()
            .cloned()
            .ok_or_else(|| argument("SAMFileWriterFactory(null)"))
    }
    pub fn setDefaultCreateMd5File(value: bool) {
        CREATE_MD5.store(value, Ordering::Relaxed);
    }
    pub fn getDefaultCreateMd5File() -> bool {
        CREATE_MD5.load(Ordering::Relaxed)
    }
    pub fn setDefaultCreateIndexWhileWriting(value: bool) {
        CREATE_INDEX.store(value, Ordering::Relaxed);
    }
    pub fn getDefaultCreateIndexWhileWriting() -> bool {
        CREATE_INDEX.load(Ordering::Relaxed)
    }
    pub fn setCreateIndex(&mut self, value: bool) -> &mut Self {
        self.0.create_index = value;
        self
    }
    pub fn setCreateMd5File(&mut self, value: bool) -> &mut Self {
        self.0.md5 = value;
        self
    }
    pub fn setDeflaterFactory(
        &mut self,
        value: impl Into<Option<DeflaterFactory>>,
    ) -> Result<&mut Self> {
        self.0.deflater = value
            .into()
            .ok_or_else(|| argument("null deflater factory"))?;
        Ok(self)
    }
    pub fn setCompressionLevel(&mut self, value: i32) -> &mut Self {
        self.0.level = value.clamp(0, 9);
        self
    }
    pub fn getCompressionLevel(&self) -> i32 {
        self.0.level
    }
    pub fn setMaxRecordsInRam(&mut self, value: i32) -> &mut Self {
        self.0.limit = Some(value);
        self
    }
    /// HTSJDK unboxes a nullable Integer. An unset limit on the factory
    /// therefore fails here, while writer construction uses its own default.
    pub fn getMaxRecordsInRam(&self) -> Result<i32> {
        self.0.limit.ok_or_else(||SAMRecordError::NullPointer("Cannot invoke \"java.lang.Integer.intValue()\" because \"this.maxRecordsInRam\" is null".to_owned()).into())
    }
    pub fn setUseAsyncIo(&mut self, value: bool) -> &mut Self {
        self.0.asynchronous = value;
        self
    }
    pub fn setAsyncOutputBufferSize(&mut self, value: i32) -> &mut Self {
        self.0.queue = value;
        self
    }
    pub fn setBufferSize(&mut self, value: i32) -> &mut Self {
        self.0.buffer = value;
        self
    }
    pub fn setTempDirectory(&mut self, path: Option<&Path>) -> &mut Self {
        self.0.temp = path.map(Path::to_owned);
        self
    }
    pub fn getTempDirectory(&self) -> Option<&Path> {
        self.0.temp.as_deref()
    }
    pub fn setSamFlagFieldOutput(
        &mut self,
        value: impl Into<Option<SamFlagField>>,
    ) -> Result<&mut Self> {
        self.0.flags = value
            .into()
            .ok_or_else(|| argument("Sam flag field was null"))?;
        Ok(self)
    }
    pub fn setCRAMEncodingStrategy(
        &mut self,
        value: impl Into<Option<CRAMEncodingStrategy>>,
    ) -> Result<&mut Self> {
        self.0.strategy = value
            .into()
            .ok_or_else(|| argument("CRAM encoding strategy was null"))?;
        Ok(self)
    }
    pub fn getCRAMEncodingStrategy(&self) -> &CRAMEncodingStrategy {
        &self.0.strategy
    }
    pub fn getCRAMEncodingStrategyMut(&mut self) -> &mut CRAMEncodingStrategy {
        &mut self.0.strategy
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }

    fn dispatch(
        &self,
        header: Arc<SAMFileHeader>,
        format: Format,
        abandon: bool,
        operation: impl FnOnce(Arc<SAMFileHeader>) -> Result<FactorySAMFileWriter<'static>>
            + Send
            + 'static,
    ) -> Result<FactorySAMFileWriter<'static>> {
        if !self.0.asynchronous {
            return operation(header);
        }
        // Preserve the original header, including its version, when no
        // mutation of the sort-order field is needed.
        let shared_header = (header.getAttribute(SAMFileHeader::SORT_ORDER_TAG)
            == Some(header.getSortOrder().name()))
        .then(|| Arc::clone(&header));
        let worker = AsyncSAMFileWriter::withFactoryPolicy(
            move || operation(header),
            self.0.queue,
            abandon,
        )?;
        let mut writer = FactorySAMFileWriter::new(worker, format);
        writer.asynchronous = true;
        writer.shared_header = shared_header;
        Ok(writer)
    }
    pub fn makeSAMWriter(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        presorted: bool,
        path: impl AsRef<Path>,
    ) -> Result<FactorySAMFileWriter<'static>> {
        self.path_writer(
            header.into(),
            presorted,
            path.as_ref(),
            Format::SAM_TYPE,
            self.0.level,
        )
    }
    pub fn makeBAMWriter(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        presorted: bool,
        path: impl AsRef<Path>,
    ) -> Result<FactorySAMFileWriter<'static>> {
        self.makeBAMWriterWithCompressionLevel(header, presorted, path, self.0.level)
    }
    pub fn makeBAMWriterWithCompressionLevel(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        presorted: bool,
        path: impl AsRef<Path>,
        compressionLevel: i32,
    ) -> Result<FactorySAMFileWriter<'static>> {
        self.path_writer(
            header.into(),
            presorted,
            path.as_ref(),
            Format::BAM_TYPE,
            compressionLevel,
        )
    }
    fn path_writer(
        &self,
        header: Arc<SAMFileHeader>,
        presorted: bool,
        path: &Path,
        format: Format,
        level: i32,
    ) -> Result<FactorySAMFileWriter<'static>> {
        let mut settings = self.0.clone();
        settings.level = level;
        let path = path.to_owned();
        let abandon = matches!(format, Format::BAM_TYPE | Format::SAM_TYPE);
        self.dispatch(header, format, abandon, move |header| {
            let (output, digest) = settings.output(&path, format)?;
            settings.stream(header, presorted, format, output, Some((&path, digest)))
        })
    }
    pub fn makeSAMWriterToStream(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        presorted: bool,
        output: impl Write + Send + 'static,
    ) -> Result<FactorySAMFileWriter<'static>> {
        let settings = self.0.clone();
        self.dispatch(header.into(), Format::SAM_TYPE, false, move |header| {
            settings.stream(header, presorted, Format::SAM_TYPE, output, None)
        })
    }
    pub fn makeBAMWriterToStream(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        presorted: bool,
        output: impl Write + Send + 'static,
    ) -> Result<FactorySAMFileWriter<'static>> {
        let settings = self.0.clone();
        self.dispatch(header.into(), Format::BAM_TYPE, false, move |header| {
            settings.stream(header, presorted, Format::BAM_TYPE, output, None)
        })
    }
    pub fn makeSAMWriterBorrowed<'a>(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        presorted: bool,
        output: impl Write + 'a,
    ) -> Result<FactorySAMFileWriter<'a>> {
        self.0.check_borrowed()?;
        self.0
            .stream(header.into(), presorted, Format::SAM_TYPE, output, None)
    }
    pub fn makeBAMWriterBorrowed<'a>(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        presorted: bool,
        output: impl Write + 'a,
    ) -> Result<FactorySAMFileWriter<'a>> {
        self.0.check_borrowed()?;
        self.0
            .stream(header.into(), presorted, Format::BAM_TYPE, output, None)
    }
    pub fn makeSAMOrBAMWriter(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        presorted: bool,
        path: impl AsRef<Path>,
    ) -> Result<FactorySAMFileWriter<'static>> {
        let path = path.as_ref();
        if Format::SAM_TYPE.hasValidFileExtension(path.file_name().and_then(|s| s.to_str())) {
            self.makeSAMWriter(header, presorted, path)
        } else {
            if !Format::BAM_TYPE.hasValidFileExtension(path.file_name().and_then(|s| s.to_str())) {
                log().info([format!(
                    "Unknown file extension, assuming BAM format when writing file: {}",
                    uri(path)
                )]);
            }
            self.makeBAMWriter(header, presorted, path)
        }
    }
    pub fn makeWriter(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        presorted: bool,
        path: impl AsRef<Path>,
        referenceFasta: Option<&Path>,
    ) -> Result<FactorySAMFileWriter<'static>> {
        let path = path.as_ref();
        if Format::CRAM_TYPE.hasValidFileExtension(path.file_name().and_then(|s| s.to_str())) {
            self.makeCRAMWriter(header, presorted, path, referenceFasta)
        } else {
            self.makeSAMOrBAMWriter(header, presorted, path)
        }
    }
    pub fn makeCRAMWriterToStream<'a>(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        output: impl Write + 'a,
        referenceFasta: Option<&Path>,
    ) -> Result<FactorySAMFileWriter<'a>> {
        let source = ReferenceSource::fromOptionalPath(referenceFasta).map_err(reference_error)?;
        let writer = CRAMFileWriter::withOwnedEncodingStrategy(
            self.0.strategy.clone(),
            output,
            None,
            true,
            Box::new(source),
            header.into(),
            None,
        )?;
        Ok(FactorySAMFileWriter::new(writer, Format::CRAM_TYPE))
    }
    pub fn makeCRAMWriterPresorted(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        path: impl AsRef<Path>,
        referenceFasta: Option<&Path>,
    ) -> Result<FactorySAMFileWriter<'static>> {
        self.makeCRAMWriter(header, true, path, referenceFasta)
    }
    pub fn makeCRAMWriter(
        &self,
        header: impl Into<Arc<SAMFileHeader>>,
        presorted: bool,
        path: impl AsRef<Path>,
        referenceFasta: Option<&Path>,
    ) -> Result<FactorySAMFileWriter<'static>> {
        let path = path.as_ref();
        let source: Box<dyn CRAMReferenceSource> = match referenceFasta {
            Some(reference) => {
                Box::new(ReferenceSource::fromPath(reference).map_err(reference_error)?)
            }
            None => {
                let log = log();
                let reference = Defaults::REFERENCE_FASTA;
                let reference = reference.map_or("null".into(), |p| p.display().to_string());
                let download = Defaults::USE_CRAM_REF_DOWNLOAD;
                for line in [
                    format!("Reference fasta is not provided when writing CRAM file {}", uri(path)),
                    "Will attempt to use a default reference or download as set by defaults:".into(),
                    format!("Default REFERENCE_FASTA (-Dsamjdk.reference_fasta): {reference}"),
                    format!("Default USE_CRAM_REF_DOWNLOAD (-Dsamjdk.use_cram_ref_download): {download}"),
                ] {
                    log.info([line]);
                }
                ReferenceSource::getDefaultCRAMReferenceSource()
            }
        };
        let mut index: Option<Output> = None;
        if self.0.create_index {
            if IOUtil::isRegularPath(path) {
                let file = create(&extension(path, ".bai"), "Error creating index file for: ")?;
                index = Some(Box::new(file));
            } else {
                warn_no_regular_file("index", "CRAM", path);
            }
        }
        let (output, digest) = self.0.output(path, Format::CRAM_TYPE)?;
        let writer = CRAMFileWriter::withOwnedEncodingStrategy(
            self.0.strategy.clone(),
            output,
            index,
            presorted,
            source,
            header.into(),
            Some(&uri(path)),
        )?;
        let mut result = FactorySAMFileWriter::new(writer, Format::CRAM_TYPE);
        result.digest = digest;
        Ok(result)
    }
}

// A BAM path receives one BGZF member at a time from send_block.
struct BufferedBamFile {
    output: BufferedFile,
    offset: usize,
}

impl Write for BufferedBamFile {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let out = self.output.writer();
        let total = self.offset + data.len();
        // When a whole member fits, a single write has the same effect. On
        // overflow match writeGzipBlock's field boundaries: the next header
        // can reach disk even though the payload is still buffered. The EOF
        // marker is always written in one call after an explicit flush.
        let end = if total <= BgzfConstants::EMPTY_GZIP_BLOCK.len()
            || (data.len() < out.capacity() && data.len() <= out.capacity() - out.buffer().len())
        {
            total
        } else {
            let footer = total - BgzfConstants::BLOCK_FOOTER_LENGTH;
            [
                1,
                2,
                3,
                4,
                8,
                9,
                10,
                12,
                13,
                14,
                16,
                BgzfConstants::BLOCK_HEADER_LENGTH,
                footer,
                footer + 4,
            ]
            .into_iter()
            .find(|&end| end > self.offset)
            .unwrap_or(total)
        };
        let written = out.write(&data[..end - self.offset])?;
        self.offset += written;
        if self.offset == total {
            self.offset = 0;
        }
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

impl Settings {
    fn check_borrowed(&self) -> Result<()> {
        if self.asynchronous {
            return Err(argument(
                "Asynchronous output requires an owned, Send writer",
            ));
        }
        Ok(())
    }
    fn output(&self, path: &Path, format: Format) -> Result<(Output, Option<Digest>)> {
        let checksum = self.md5 && (format != Format::BAM_TYPE || IOUtil::isRegularPath(path));
        if self.md5 && !checksum {
            warn_no_regular_file("MD5 file", "BAM", path);
        }
        let context = if format == Format::CRAM_TYPE {
            "Error creating CRAM file: "
        } else {
            "Error opening file: "
        };
        let file = create(path, context)?;
        let output: Output = if format == Format::BAM_TYPE && self.buffer > 0 {
            Box::new(BufferedBamFile {
                output: BufferedFile::new(file, self.buffer as usize),
                offset: 0,
            })
        } else if format == Format::CRAM_TYPE && self.buffer > 0 {
            Box::new(BufferedFile::new(file, self.buffer as usize))
        } else {
            Box::new(file)
        };
        if !checksum {
            return Ok((output, None));
        }
        let digest = Digest(Rc::new(RefCell::new(Md5CalculatingOutputStream::new(
            output,
            Some(&extension(path, ".md5")),
        ))));
        Ok((Box::new(digest.clone()), Some(digest)))
    }
    fn initialize<S: SAMWriterSink>(
        &self,
        writer: &mut SAMFileWriterImpl<S>,
        header: Arc<SAMFileHeader>,
        presorted: bool,
    ) -> Result<()> {
        writer.setSortOrder(header.getSortOrder(), presorted)?;
        if let Some(limit) = self.limit {
            writer.setMaxRecordsInRam(limit)?;
        }
        if let Some(temp) = self.temp.as_deref() {
            writer.setTempDirectory(Some(temp));
        }
        writer.setSharedHeader(header)
    }
    fn stream<'a>(
        &self,
        header: Arc<SAMFileHeader>,
        presorted: bool,
        format: Format,
        output: impl Write + 'a,
        file: Option<(&Path, Option<Digest>)>,
    ) -> Result<FactorySAMFileWriter<'a>> {
        let (path, digest) = file.map_or((None, None), |(path, digest)| (Some(path), digest));
        if format == Format::SAM_TYPE {
            let flags = if self.flags == SamFlagField::NONE {
                Defaults::SAM_FLAG_FIELD_FORMAT
            } else {
                self.flags
            };
            let mut writer = if path.is_some() {
                SAMTextWriter::with_file_output(output, flags)
            } else {
                SAMTextWriter::withFlagField(output, flags)?
            };
            self.initialize(&mut writer, header, presorted)?;
            let mut result = FactorySAMFileWriter::new(writer, format);
            result.digest = digest;
            Ok(result)
        } else {
            let mut writer = match path {
                Some(path) => BAMFileWriter::withPath(output, path, self.level, self.deflater)?,
                None => {
                    BAMFileWriter::withDeflaterFactory(output, None, self.level, self.deflater)?
                }
            };
            if let Some(digest) = digest {
                writer.setOutputCloseAction(move || digest.0.borrow_mut().close());
            }
            let mut create_index = self.create_index && path.is_some();
            if let Some(path) = path.filter(|path| create_index && !IOUtil::isRegularPath(path)) {
                warn_no_regular_file("index", "BAM", path);
                create_index = false;
            }
            self.initialize(&mut writer, header, presorted)?;
            if create_index && writer.getSortOrder() == Some(SortOrder::coordinate) {
                writer.enableBamIndexConstruction()?;
            }
            Ok(FactorySAMFileWriter::new(writer, format))
        }
    }
}
