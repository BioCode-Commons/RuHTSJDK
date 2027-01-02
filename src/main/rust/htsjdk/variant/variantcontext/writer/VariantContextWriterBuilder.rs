/*
 * Copyright (c) 2014 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Configure VCF, block-compressed VCF, and BCF output. Each build consumes
//! an installed stream. Paths and index creators persist across builds.
//! Block-compressed VCF replaces the current creator with a new Tabix creator.
#![allow(non_snake_case, non_camel_case_types)]
use super::{
    super::{VariantContext, VariantContextError},
    BCF2Writer, IndexingVariantContextWriter as Base, Options as Opt, VCFWriter,
    VariantContextWriter,
};
use crate::htsjdk::{
    samtools::{
        util::{
            AbstractAsyncWriter, BlockCompressedOutputStream, FileExtensions as Ext, IOUtil, Log,
            Md5CalculatingOutputStream, RuntimeIOException,
        },
        Defaults, SAMSequenceDictionary,
    },
    tribble::index::{
        tabix::{TabixFormat, TabixIndexCreator},
        DynamicIndexCreator, IndexBalanceApproach, IndexCreator,
    },
    variant::vcf::VCFHeader,
};
use std::{
    collections::BTreeSet,
    fmt,
    fs::OpenOptions,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc::{sync_channel, SyncSender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
};

type Writer = Box<dyn VariantContextWriter>;
type Output = Box<dyn Write + Send>;
static DEFAULT_MASK: AtomicU8 = AtomicU8::new(1 << Opt::INDEX_ON_THE_FLY.ordinal());

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OutputType {
    UNSPECIFIED,
    VCF,
    BCF,
    BLOCK_COMPRESSED_VCF,
    VCF_STREAM,
    BCF_STREAM,
}
use OutputType as Type;
impl OutputType {
    pub const fn values() -> [Self; 6] {
        [
            Self::UNSPECIFIED,
            Self::VCF,
            Self::BCF,
            Self::BLOCK_COMPRESSED_VCF,
            Self::VCF_STREAM,
            Self::BCF_STREAM,
        ]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::UNSPECIFIED => "UNSPECIFIED",
            Self::VCF => "VCF",
            Self::BCF => "BCF",
            Self::BLOCK_COMPRESSED_VCF => "BLOCK_COMPRESSED_VCF",
            Self::VCF_STREAM => "VCF_STREAM",
            Self::BCF_STREAM => "BCF_STREAM",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values().into_iter().find(|t| t.name() == name).ok_or_else(|| format!(
            "No enum constant htsjdk.variant.variantcontext.writer.VariantContextWriterBuilder.OutputType.{name}"
        ))
    }
}
impl fmt::Display for OutputType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

pub struct VariantContextWriterBuilder {
    dictionary: Option<SAMSequenceDictionary>,
    ty: Type,
    path: Option<PathBuf>,
    stream: Option<Output>,
    creator: Option<Box<dyn Install>>,
    buffer: i32,
    discard_unflushed: bool,
    parallel_bgzf: bool,
    md5: bool,
    options: BTreeSet<Opt>,
}
fn argument(message: impl Into<String>) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        VariantContextError::argument(message),
    )
}
impl Default for VariantContextWriterBuilder {
    fn default() -> Self {
        Self::new()
    }
}
impl VariantContextWriterBuilder {
    // The configured sink already carries the selected index creator,
    // dictionary and file location for both plain and BGZF destinations.
    fn createVCFWriter<W: Write + 'static, I: IndexCreator + 'static>(
        base: Base<W, I>,
        sites: bool,
        allow_missing: bool,
        full: bool,
    ) -> Writer {
        Box::new(VCFWriter::fromIndexingWriter(
            base,
            sites,
            allow_missing,
            full,
        ))
    }

    /// The initial defaults. Use defaultOptions() for the current process defaults.
    pub const DEFAULT_OPTIONS: [Opt; 1] = [Opt::INDEX_ON_THE_FLY];
    pub const NO_OPTIONS: [Opt; 0] = [];
    pub const FILE_TYPES: [Type; 3] = [Type::VCF, Type::BCF, Type::BLOCK_COMPRESSED_VCF];
    pub const STREAM_TYPES: [Type; 2] = [Type::VCF_STREAM, Type::BCF_STREAM];

    pub fn new() -> Self {
        let mut options = Self::defaultOptions();
        if Defaults::USE_ASYNC_IO_WRITE_FOR_TRIBBLE {
            options.insert(Opt::USE_ASYNC_IO);
        }
        Self {
            dictionary: None,
            ty: Type::UNSPECIFIED,
            path: None,
            stream: None,
            creator: None,
            buffer: Defaults::BUFFER_SIZE,
            discard_unflushed: false,
            parallel_bgzf: false,
            md5: Defaults::CREATE_MD5,
            options,
        }
    }
    pub fn defaultOptions() -> BTreeSet<Opt> {
        let mask = DEFAULT_MASK.load(Ordering::Relaxed);
        Opt::values()
            .into_iter()
            .filter(|o| mask & (1 << o.ordinal()) != 0)
            .collect()
    }
    pub fn setDefaultOption(option: Opt) {
        DEFAULT_MASK.fetch_or(1 << option.ordinal(), Ordering::Relaxed);
    }
    pub fn unsetDefaultOption(option: Opt) {
        DEFAULT_MASK.fetch_and(!(1 << option.ordinal()), Ordering::Relaxed);
    }
    pub fn setReferenceDictionary(
        &mut self,
        dictionary: impl Into<Option<SAMSequenceDictionary>>,
    ) -> &mut Self {
        self.dictionary = dictionary.into();
        self
    }
    /// Opt in for a new, private, unindexed local BGZF output only.
    /// Complete members are written in order. Close before reading the file.
    #[doc(hidden)]
    pub fn prepare_unindexed_bgzf(&mut self) {
        self.parallel_bgzf = true;
    }

    pub fn setOutputFile(&mut self, path: impl AsRef<Path>) -> io::Result<&mut Self> {
        self.setOutputPath(path)
    }
    pub fn setOutputPath(&mut self, path: impl AsRef<Path>) -> io::Result<&mut Self> {
        // Java Path removes repeated and trailing separators before both
        // inference and opening the output. Preserve explicit dot components.
        let path = self.path.insert(IOUtil::java_file(path.as_ref()));
        self.stream = None;
        self.ty = Self::output_type(path)?;
        Ok(self)
    }
    pub fn setOutputFileType(&mut self, ty: Type) -> io::Result<&mut Self> {
        if !Self::FILE_TYPES.contains(&ty) {
            return Err(argument("Must choose a file type, not other output types."));
        }
        if self.path.is_none() || self.stream.is_some() {
            return Err(argument(
                "Cannot set a file type if the output is not to a file.",
            ));
        }
        self.ty = ty;
        Ok(self)
    }
    pub fn setOutputVCFStream(&mut self, stream: impl Write + Send + 'static) -> &mut Self {
        self.stream = Some(Box::new(stream));
        self.path = None;
        self.ty = Type::VCF_STREAM;
        self
    }
    pub fn setOutputBCFStream(&mut self, stream: impl Write + Send + 'static) -> &mut Self {
        self.setOutputVCFStream(stream);
        self.ty = Type::BCF_STREAM;
        self
    }
    pub fn setOutputStream(&mut self, stream: impl Write + Send + 'static) -> &mut Self {
        self.setOutputVCFStream(stream)
    }
    pub fn setIndexCreator(&mut self, creator: impl IndexCreator + Send + 'static) -> &mut Self {
        self.creator = Some(Box::new(SharedIndex(Arc::new(Mutex::new(creator)))));
        self
    }
    pub fn clearIndexCreator(&mut self) -> &mut Self {
        self.creator = None;
        self
    }
    /// For file-backed writers whose caller explicitly closes on success
    /// only. Like Java BufferedOutputStream, discard pending bytes if the
    /// stream is abandoned. Explicit flush/close and already written bytes
    /// are unaffected. The default remains Rust's flush-on-drop behavior.
    pub fn setDiscardUnflushedOnDrop(&mut self, discard: bool) -> &mut Self {
        self.discard_unflushed = discard;
        self
    }

    pub fn setBuffer(&mut self, size: i32) -> &mut Self {
        self.buffer = size;
        self
    }
    pub fn unsetBuffering(&mut self) -> &mut Self {
        self.setBuffer(0)
    }
    pub fn setCreateMD5(&mut self, enabled: bool) -> &mut Self {
        self.md5 = enabled;
        self
    }
    pub fn enableCreateMD5(&mut self) -> &mut Self {
        self.setCreateMD5(true)
    }
    pub fn unsetCreateMD5(&mut self) -> &mut Self {
        self.setCreateMD5(false)
    }
    pub fn setOptions(&mut self, options: impl IntoIterator<Item = Opt>) -> &mut Self {
        self.options = options.into_iter().collect();
        self
    }
    pub fn setOption(&mut self, option: Opt) -> &mut Self {
        self.options.insert(option);
        self
    }
    pub fn unsetOption(&mut self, option: Opt) -> &mut Self {
        self.options.remove(&option);
        self
    }
    pub fn modifyOption(&mut self, option: Opt, enabled: bool) -> &mut Self {
        if enabled {
            self.setOption(option)
        } else {
            self.unsetOption(option)
        }
    }
    pub fn clearOptions(&mut self) -> &mut Self {
        self.options.clear();
        self
    }
    pub(crate) fn isOptionSet(&self, option: Opt) -> bool {
        self.options.contains(&option)
    }
    pub fn determineOutputTypeFromFile(path: impl AsRef<Path>) -> io::Result<Type> {
        Self::output_type(&IOUtil::java_file(path.as_ref()))
    }
    fn output_type(path: &Path) -> io::Result<Type> {
        if path.has_root() && path.parent().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                VariantContextError::null(
                    r#"Cannot invoke "java.nio.file.Path.toString()" because the return value of "java.nio.file.Path.getFileName()" is null"#,
                ),
            ));
        }
        // Path::file_name skips a trailing ".". The Java extension checks
        // see the literal final component, including "." and "..".
        let text = path.to_string_lossy();
        let name = text
            .rsplit(std::path::is_separator)
            .next()
            .unwrap_or_default();
        if name.ends_with(Ext::BCF) {
            return Ok(Type::BCF);
        }
        if IOUtil::hasBlockCompressedExtension(name) {
            return Ok(Type::BLOCK_COMPRESSED_VCF);
        }
        if name.ends_with(Ext::VCF) {
            return Ok(Type::VCF);
        }
        match path.canonicalize() {
            Ok(real) if real.as_os_str() != path.as_os_str() => return Self::output_type(&real),
            Err(e) if e.kind() == io::ErrorKind::NotADirectory => {
                return Err(io::Error::other(RuntimeIOException::withMessageAndCause(
                    format!(
                        "java.nio.file.FileSystemException: {}: Not a directory",
                        path.display()
                    ),
                    e,
                )));
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(io::Error::other(RuntimeIOException::withCause(e)))
            }
            _ => {}
        }
        Ok(if path.exists() && !path.is_file() && !path.is_dir() {
            Type::VCF_STREAM
        } else {
            Type::UNSPECIFIED
        })
    }
    pub fn build(&mut self) -> io::Result<Writer> {
        self.buildWithOpenOptions(OpenOptions::new().write(true).create(true).truncate(true))
    }
    /// Native equivalent of the Java OpenOption varargs overload.
    pub fn buildWithOpenOptions(&mut self, open: &OpenOptions) -> io::Result<Writer> {
        let ty = match self.ty {
            Type::UNSPECIFIED => return Err(argument(format!(
                "Output format type is not set, or could not be inferred from the output path. If a path was used, does it have a valid VCF extension ({})?",
                Ext::VCF_LIST.join(", ")
            ))),
            t if self.isOptionSet(Opt::FORCE_BCF) => {
                if Self::FILE_TYPES.contains(&t) { Type::BCF } else { Type::BCF_STREAM }
            }
            t => t,
        };
        let mut digest = None;
        let output: Output = if let Some(path) = &self.path {
            let file = open.open(path).map_err(|e| {
                io::Error::other(RuntimeIOException::withMessageAndCause(
                    format!("File not found: {}", path.display()),
                    e,
                ))
            })?;
            if self.md5 {
                digest = Some(IOUtil::addExtension(path, Ext::MD5));
            }
            if self.buffer > 0 {
                let buffered = BufWriter::with_capacity(self.buffer as usize, file);
                if self.discard_unflushed {
                    Box::new(ExplicitFlush(Some(buffered)))
                } else {
                    Box::new(buffered)
                }
            } else {
                Box::new(file)
            }
        } else {
            self.stream
                .take()
                .ok_or_else(|| argument("The output stream has already been consumed."))?
        };
        if matches!(ty, Type::VCF | Type::BCF)
            && self.dictionary.is_none()
            && self.isOptionSet(Opt::INDEX_ON_THE_FLY)
        {
            return Err(argument(
                "A reference dictionary is required for creating Tribble indices on the fly",
            ));
        }
        if ty == Type::BLOCK_COMPRESSED_VCF {
            self.setIndexCreator(TabixIndexCreator::withOwnedDictionary(
                self.dictionary.clone(),
                TabixFormat::VCF,
            ));
        }
        if ty == Type::BCF_STREAM && self.isOptionSet(Opt::INDEX_ON_THE_FLY) {
            Log::getInstance("htsjdk.variant.variantcontext.writer.VariantContextWriter").warn([
                "BCF index creation not supported for stream output, index will not be created",
            ]);
            self.unsetOption(Opt::INDEX_ON_THE_FLY);
        }
        let config = Config {
            implicit_path: self.path.is_none() && self.creator.is_none(),
            ty,
            output,
            digest,
            path: self.path.clone(),
            dictionary: self.dictionary.clone(),
            sites: self.isOptionSet(Opt::DO_NOT_WRITE_GENOTYPES),
            allow_missing: self.isOptionSet(Opt::ALLOW_MISSING_FIELDS_IN_HEADER),
            full: self.isOptionSet(Opt::WRITE_FULL_FORMAT_FIELD),
            asynchronous: self.isOptionSet(Opt::USE_ASYNC_IO),
            parallel_bgzf: self.parallel_bgzf && !self.md5,
        };
        if self.isOptionSet(Opt::INDEX_ON_THE_FLY) {
            if let Some(creator) = self.creator.as_ref() {
                return creator.install(config);
            }
            let index = DynamicIndexCreator::new(
                self.path.as_deref().unwrap_or_else(|| Path::new("")),
                IndexBalanceApproach::FOR_SEEK_TIME,
            );
            config.install(Some(index))
        } else {
            config.install::<DynamicIndexCreator>(None)
        }
    }
}

// Ownership is taken only by Drop, after the final borrow has ended.
// into_parts never writes and never masks an earlier I/O failure.
struct ExplicitFlush(Option<BufWriter<std::fs::File>>);
impl Write for ExplicitFlush {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.as_mut().expect("active output").write(bytes)
    }
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.as_mut().expect("active output").write_all(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.as_mut().expect("active output").flush()
    }
}
impl Drop for ExplicitFlush {
    fn drop(&mut self) {
        if let Some(buffered) = self.0.take() {
            let _ = buffered.into_parts();
        }
    }
}

// Erase only the constructor. The actual creator and its output index stay
// strongly typed throughout indexing and sidecar serialization.
trait Install: Send {
    fn install(&self, config: Config) -> io::Result<Writer>;
}

// Java passes the same creator to every writer until it is replaced or
// cleared. A writer can outlive the builder or move to a worker thread.
struct SharedIndex<I>(Arc<Mutex<I>>);
impl<I> SharedIndex<I> {
    fn lock(&self) -> std::sync::MutexGuard<'_, I> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}
impl<I: IndexCreator + Send + 'static> Install for SharedIndex<I> {
    fn install(&self, config: Config) -> io::Result<Writer> {
        config.install(Some(Self(Arc::clone(&self.0))))
    }
}
impl<I: IndexCreator> IndexCreator for SharedIndex<I> {
    type Output = I::Output;
    fn addFeature(
        &mut self,
        feature: &dyn crate::htsjdk::tribble::Feature,
        file_position: i64,
    ) -> io::Result<()> {
        self.lock().addFeature(feature, file_position)
    }
    fn finalizeIndex(&mut self, final_file_position: i64) -> io::Result<Self::Output> {
        self.lock().finalizeIndex(final_file_position)
    }
    fn requiresIndexSequenceDictionary(&self) -> bool {
        self.lock().requiresIndexSequenceDictionary()
    }
    fn setIndexSequenceDictionary(&mut self, dictionary: &SAMSequenceDictionary) {
        self.lock().setIndexSequenceDictionary(dictionary);
    }
}
struct Config {
    implicit_path: bool,
    ty: Type,
    output: Output,
    digest: Option<PathBuf>,
    path: Option<PathBuf>,
    dictionary: Option<SAMSequenceDictionary>,
    sites: bool,
    allow_missing: bool,
    full: bool,
    asynchronous: bool,
    parallel_bgzf: bool,
}
impl Config {
    fn install<I: IndexCreator + Send + 'static>(self, index: Option<I>) -> io::Result<Writer> {
        if self.asynchronous {
            return Ok(Box::new(Queued::new(move || self.direct(index))?));
        }
        self.direct(index)
    }
    fn direct<I: IndexCreator + 'static>(self, index: Option<I>) -> io::Result<Writer> {
        let location = self.path.as_deref();
        let name = Base::<Output, I>::writerName(location, Some(""))?;
        let output = if let Some(path) = self.digest {
            Destination::Md5(Md5CalculatingOutputStream::new(self.output, Some(&path)))
        } else {
            Destination::Raw(self.output)
        };
        if self.ty == Type::BLOCK_COMPRESSED_VCF {
            let mut sink = Bgzf::new(output, location)?;
            if self.parallel_bgzf
                && index.is_none()
                && !self.asynchronous
                && location.is_some_and(Path::is_file)
            {
                let cpus = std::thread::available_parallelism().map_or(1, usize::from);
                if cpus >= 4 {
                    sink.stream.begin_sorted_members((cpus - 2).min(4));
                }
            }
            let base = Base::withIndexCreator(name, location, sink, self.dictionary, index)
                .withLocationAwareOutput()
                .withCloseAction(Bgzf::close);
            Ok(VariantContextWriterBuilder::createVCFWriter(
                base,
                self.sites,
                self.allow_missing,
                self.full,
            ))
        } else {
            let base = Base::withIndexCreator(name, location, output, self.dictionary, index)
                .withImplicitIndexPath(self.implicit_path)
                .withCloseAction(Destination::close);
            if matches!(self.ty, Type::BCF | Type::BCF_STREAM) {
                Ok(Box::new(BCF2Writer::fromIndexingWriter(base, self.sites)))
            } else {
                Ok(VariantContextWriterBuilder::createVCFWriter(
                    base,
                    self.sites,
                    self.allow_missing,
                    self.full,
                ))
            }
        }
    }
}

enum Destination {
    Raw(Output),
    Md5(Md5CalculatingOutputStream<Output>),
}
impl Destination {
    fn close(&mut self) -> io::Result<()> {
        match self {
            Self::Raw(output) => output.flush(),
            Self::Md5(output) => output.close(),
        }
    }
}
impl Write for Destination {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Raw(output) => output.write(bytes),
            Self::Md5(output) => Write::write(output, bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Raw(output) => output.flush(),
            Self::Md5(output) => output.flush(),
        }
    }
}
#[derive(Clone)]
struct Shared(Arc<Mutex<Destination>>);
impl Write for Shared {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).flush()
    }
}
struct Bgzf {
    stream: BlockCompressedOutputStream<'static>,
    output: Shared,
}
impl Bgzf {
    fn new(output: Destination, path: Option<&Path>) -> io::Result<Self> {
        let output = Shared(Arc::new(Mutex::new(output)));
        let stream = BlockCompressedOutputStream::new(output.clone(), path)?;
        Ok(Self { stream, output })
    }
    fn close(&mut self) -> io::Result<()> {
        self.stream.end_sorted_members()?;
        self.stream.close()?;
        self.output
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .close()
    }
}
impl crate::htsjdk::samtools::util::LocationAware for Bgzf {
    fn getPosition(&self) -> i64 {
        self.stream.getPosition()
    }
}
impl Write for Bgzf {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        Write::write(&mut self.stream, b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.end_sorted_members()?;
        self.stream.flush()
    }
}

impl Drop for Bgzf {
    fn drop(&mut self) {
        // A parser failure abandons the partial member but the full members
        // preceding it must still reach the original buffered destination.
        let _ = self.stream.end_sorted_members();
    }
}

// BlockCompressedOutputStream can hold a borrowed non-Send writer. Build it
// directly on its owner thread, sending only owned configuration and data.
// Header changes block for the worker's result, while records use a bounded
// FIFO and close drains and joins it before returning.
enum Command {
    Header(Box<VCFHeader>, bool, SyncSender<io::Result<()>>),
    Record(Box<VariantContext>),
}
struct Queued {
    input: Option<SyncSender<Command>>,
    worker: Option<JoinHandle<io::Result<()>>>,
}
impl Queued {
    fn new(build: impl FnOnce() -> io::Result<Writer> + Send + 'static) -> io::Result<Self> {
        let (input, receiver) =
            sync_channel(AbstractAsyncWriter::<VariantContext>::DEFAULT_QUEUE_SIZE as usize);
        let (started, ready) = sync_channel(0);
        let worker = thread::Builder::new()
            .name("VariantContextWriter".into())
            .spawn(move || {
                let mut writer = build()?;
                if started.send(()).is_err() {
                    return writer.close();
                }
                for command in receiver {
                    match command {
                        Command::Header(header, write, response) => {
                            let result = if write {
                                writer.writeHeader(&header)
                            } else {
                                writer.setHeader(&header)
                            };
                            let _ = response.send(result);
                        }
                        Command::Record(vc) => writer.add(*vc)?,
                    }
                }
                writer.close()
            })?;
        let mut queue = Self {
            input: Some(input),
            worker: Some(worker),
        };
        if ready.recv().is_err() {
            queue.close()?;
            return Err(Self::closed());
        }
        Ok(queue)
    }
    fn closed() -> io::Error {
        io::Error::new(
            io::ErrorKind::BrokenPipe,
            RuntimeIOException::withMessage("Attempt to add record to closed writer."),
        )
    }
    fn send(&mut self, command: Command) -> io::Result<()> {
        let input = self.input.as_ref().ok_or_else(Self::closed)?;
        if input.send(command).is_err() || self.worker.as_ref().is_some_and(JoinHandle::is_finished)
        {
            self.close()?;
            return Err(Self::closed());
        }
        Ok(())
    }
    fn header(&mut self, header: &VCFHeader, write: bool) -> io::Result<()> {
        let (reply, response) = sync_channel(0);
        self.send(Command::Header(Box::new(header.clone()), write, reply))?;
        match response.recv() {
            Ok(status) => status,
            Err(_) => {
                self.close()?;
                Err(Self::closed())
            }
        }
    }
}
impl VariantContextWriter for Queued {
    fn writeHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.header(header, true)
    }
    fn setHeader(&mut self, header: &VCFHeader) -> io::Result<()> {
        self.header(header, false)
    }
    fn add(&mut self, vc: VariantContext) -> io::Result<()> {
        self.send(Command::Record(Box::new(vc)))
    }
    fn checkError(&self) -> bool {
        false
    }
    fn close(&mut self) -> io::Result<()> {
        self.input = None;
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("Writer thread panicked"))??;
        }
        Ok(())
    }
}
impl Drop for Queued {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
