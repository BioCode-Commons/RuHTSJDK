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

//! Configure VCF, block-compressed VCF, and BCF output. Each build takes
//! ownership of an installed stream. Paths can be reused across builds, and
//! an index creator serves them all. Replace a consumed stream before building again.
#![allow(non_snake_case, non_camel_case_types)]
use super::{
    super::{VariantContext, VariantContextError},
    BCF2Writer, IndexingVariantContextWriter as Base, Options as Opt, VCFWriter,
    VariantContextWriter,
};
use crate::htsjdk::{
    samtools::{
        util::{
            AbstractAsyncWriter, BlockCompressedOutputStream, BufferedFile, FileExtensions as Ext,
            IOUtil, Log, Md5CalculatingOutputStream, RuntimeIOException,
        },
        Defaults, SAMSequenceDictionary,
    },
    tribble::{
        index::{
            tabix::{TabixFormat, TabixIndexCreator},
            DynamicIndexCreator, IndexBalanceApproach, IndexCreator,
        },
        Feature,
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
        Arc, Mutex, MutexGuard,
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
    md5: bool,
    options: BTreeSet<Opt>,
    shares_input_header: bool,
    discard_unflushed: bool,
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
            md5: Defaults::CREATE_MD5,
            options,
            shares_input_header: false,
            discard_unflushed: true,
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
    pub fn setOutputFile(&mut self, path: impl AsRef<Path>) -> io::Result<&mut Self> {
        self.setOutputPath(path)
    }
    pub fn setOutputPath(&mut self, path: impl AsRef<Path>) -> io::Result<&mut Self> {
        let path = path.as_ref();
        self.path = Some(path.to_owned());
        self.stream = None;
        self.ty = Self::determineOutputTypeFromFile(path)?;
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
    /// The creator stays in the builder, as in HTSJDK: the writer of the next file, too, adds to
    /// it, unless `clearIndexCreator` comes first. A block-compressed file sets its own creator.
    /// Build all writers before the first of them gets a record.
    pub fn setIndexCreator(&mut self, creator: impl IndexCreator + Send + 'static) -> &mut Self {
        self.creator = Some(Box::new(Kept::new(creator)));
        self
    }
    pub fn clearIndexCreator(&mut self) -> &mut Self {
        self.creator = None;
        self
    }
    pub fn setBuffer(&mut self, size: i32) -> &mut Self {
        self.buffer = size;
        self
    }
    /// What becomes of the bytes in the buffer of a file when a writer is dropped without `close`.
    /// They are discarded, as in Java. With `false` they are written, as Rust does it by default.
    pub fn setDiscardUnflushedOnDrop(&mut self, discard: bool) -> &mut Self {
        self.discard_unflushed = discard;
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
    /// Says that the header to be written is, in HTSJDK, the very object that the reader of the
    /// records holds, also after changes. BCF then keeps their genotypes as they are, undecoded,
    /// if the lines of this header are in sorted order.
    pub fn shareInputHeader(&mut self) -> &mut Self {
        self.shares_input_header = true;
        self
    }
    pub fn clearOptions(&mut self) -> &mut Self {
        self.options.clear();
        self
    }
    pub fn isOptionSet(&self, option: Opt) -> bool {
        self.options.contains(&option)
    }
    pub fn determineOutputTypeFromFile(path: impl AsRef<Path>) -> io::Result<Type> {
        let path = path.as_ref();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.ends_with(Ext::BCF) {
            return Ok(Type::BCF);
        }
        if IOUtil::hasBlockCompressedExtensionPath(path) {
            return Ok(Type::BLOCK_COMPRESSED_VCF);
        }
        if name.ends_with(Ext::VCF) {
            return Ok(Type::VCF);
        }
        match path.canonicalize() {
            Ok(real) if real != path => return Self::determineOutputTypeFromFile(real),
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
                    IOUtil::nioOpenFailure(path, &e),
                ))
            })?;
            if self.md5 {
                digest = Some(IOUtil::addExtension(path, Ext::MD5));
            }
            match self.buffer {
                size @ 1.. if self.discard_unflushed => {
                    Box::new(BufferedFile::new(file, size as usize))
                }
                size @ 1.. => Box::new(BufWriter::with_capacity(size as usize, file)),
                _ => Box::new(file),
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
            ty,
            output,
            digest,
            path: self.path.clone(),
            dictionary: self.dictionary.clone(),
            sites: self.isOptionSet(Opt::DO_NOT_WRITE_GENOTYPES),
            allow_missing: self.isOptionSet(Opt::ALLOW_MISSING_FIELDS_IN_HEADER),
            full: self.isOptionSet(Opt::WRITE_FULL_FORMAT_FIELD),
            asynchronous: self.isOptionSet(Opt::USE_ASYNC_IO),
            shares_input_header: self.shares_input_header,
        };
        if self.isOptionSet(Opt::INDEX_ON_THE_FLY) {
            if let Some(creator) = &self.creator {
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

// Erase only the constructor. The actual creator and its output index stay
// strongly typed throughout indexing and sidecar serialization.
trait Install: Send {
    fn install(&self, config: Config) -> io::Result<Writer>;
}
impl<I: IndexCreator + Send + 'static> Install for Kept<I> {
    fn install(&self, config: Config) -> io::Result<Writer> {
        self.lock().writers += 1;
        config.install(Some(Self(self.0.clone())))
    }
}
/// An index creator that the builder keeps for further writers.
struct Kept<I>(Arc<Mutex<KeptCreator<I>>>);
struct KeptCreator<I> {
    creator: I,
    writers: usize,
}
impl<I> Kept<I> {
    fn new(creator: I) -> Self {
        let writers = 0;
        Self(Arc::new(Mutex::new(KeptCreator { creator, writers })))
    }
    fn lock(&self) -> MutexGuard<'_, KeptCreator<I>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}
impl<I: IndexCreator> IndexCreator for Kept<I> {
    type Output = I::Output;
    fn addFeature(&mut self, feature: &dyn Feature, position: i64) -> io::Result<()> {
        self.lock().creator.addFeature(feature, position)
    }
    /// The marks of one file mean nothing in another.
    fn addFeatureAt(
        &mut self,
        feature: &dyn Feature,
        mark: i64,
        locate: &dyn Fn(i64) -> i64,
    ) -> io::Result<()> {
        let mut kept = self.lock();
        if kept.writers > 1 {
            return kept.creator.addFeature(feature, locate(mark));
        }
        kept.creator.addFeatureAt(feature, mark, locate)
    }
    fn relocate(&mut self, locate: &dyn Fn(i64) -> i64) {
        let mut kept = self.lock();
        if kept.writers == 1 {
            kept.creator.relocate(locate);
        }
    }
    fn finalizeIndex(&mut self, position: i64) -> io::Result<Self::Output> {
        self.lock().creator.finalizeIndex(position)
    }
    fn setIndexSequenceDictionary(&mut self, dictionary: &SAMSequenceDictionary) {
        self.lock().creator.setIndexSequenceDictionary(dictionary);
    }
}
struct Config {
    ty: Type,
    output: Output,
    digest: Option<PathBuf>,
    path: Option<PathBuf>,
    dictionary: Option<SAMSequenceDictionary>,
    sites: bool,
    allow_missing: bool,
    full: bool,
    asynchronous: bool,
    shares_input_header: bool,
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
            let sink = Bgzf::new(output, location)?;
            let base = Base::withIndexCreator(name, location, sink, self.dictionary, index)
                .withLocationAwareOutput()
                .withCloseAction(Bgzf::close);
            Ok(Box::new(VCFWriter::fromIndexingWriter(
                base,
                self.sites,
                self.allow_missing,
                self.full,
            )))
        } else {
            let base = Base::withIndexCreator(name, location, output, self.dictionary, index)
                .withCloseAction(Destination::close);
            if matches!(self.ty, Type::BCF | Type::BCF_STREAM) {
                let mut writer = BCF2Writer::fromIndexingWriter(base, self.sites);
                writer.shared_header = self.shares_input_header.then_some(true);
                Ok(Box::new(writer))
            } else {
                Ok(Box::new(VCFWriter::fromIndexingWriter(
                    base,
                    self.sites,
                    self.allow_missing,
                    self.full,
                )))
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
    fn count_marks(&mut self) {
        self.stream.count_marks();
    }
    fn mark(&self) -> i64 {
        self.stream.mark()
    }
    fn resolve(&self, mark: i64) -> i64 {
        self.stream.resolve(mark)
    }
    fn settle(&mut self) -> io::Result<()> {
        self.stream.settle()
    }
}
impl Write for Bgzf {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        Write::write(&mut self.stream, b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

// BlockCompressedOutputStream can hold a borrowed non-Send writer. Build it
// directly on its owner thread, sending only owned configuration and data.
// Header changes block for the worker's result, while records use a bounded
// FIFO and close drains and joins it before returning.
enum Command {
    Header(Box<VCFHeader>, bool, SyncSender<io::Result<()>>),
    Record(Box<VariantContext>),
    Settle(SyncSender<io::Result<()>>),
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
                        Command::Settle(response) => {
                            let _ = response.send(writer.settle());
                        }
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
        self.ask(|reply| Command::Header(Box::new(header.clone()), write, reply))
    }
    /// Send a command and wait until the worker has done it.
    fn ask(
        &mut self,
        command: impl FnOnce(SyncSender<io::Result<()>>) -> Command,
    ) -> io::Result<()> {
        let (reply, response) = sync_channel(0);
        self.send(command(reply))?;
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
    fn settle(&mut self) -> io::Result<()> {
        self.ask(Command::Settle)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::{
        samtools::SAMSequenceRecord,
        variant::{variantcontext::VariantContextBuilder, vcf::VCFHeader},
    };

    /// As SplitVcfs does it: the writer of the second file gets the index creator of the first.
    #[test]
    fn the_writer_after_a_compressed_file_shares_its_index_creator() {
        let contig = SAMSequenceRecord::new("one", 100_000).unwrap();
        let dictionary = SAMSequenceDictionary::fromSequences([contig]).unwrap();
        let mut header = VCFHeader::new();
        header.setSequenceDictionary(&dictionary).unwrap();
        let folder = std::env::temp_dir().join(format!("shared-creator-{}", std::process::id()));
        let run = |names: [&str; 2], records: &[(usize, i64)]| {
            std::fs::create_dir_all(&folder).unwrap();
            let mut builder = VariantContextWriterBuilder::new();
            builder.setReferenceDictionary(dictionary.clone());
            let mut writers = names.map(|name| {
                builder.setOutputFile(folder.join(name)).unwrap();
                builder.build().unwrap()
            });
            let mut write = || {
                for writer in &mut writers {
                    writer.writeHeader(&header)?;
                }
                for &(file, start) in records {
                    let mut record = VariantContextBuilder::new();
                    record.chr("one").start(start).stop(start);
                    record.alleleStrings(["A", "G"]).unwrap();
                    writers[file].add(record.make().unwrap())?;
                }
                writers.iter_mut().try_for_each(|writer| writer.close())
            };
            let result: io::Result<()> = write();
            let mut files: Vec<_> = std::fs::read_dir(&folder)
                .unwrap()
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .collect();
            files.sort();
            std::fs::remove_dir_all(&folder).unwrap();
            (result.map_err(|e| e.to_string()), files.join(" "))
        };

        let end = |error: &str| Err(error.to_owned());
        let names = ["a.vcf.gz", "b.vcf"];
        // The header has 92 bytes, a record of the text 18.
        let (result, files) = run(names, &[]);
        assert_eq!(
            (result, files.as_str()),
            (Ok(()), "a.vcf.gz a.vcf.gz.tbi b.vcf b.vcf.tbi")
        );
        let (result, files) = run(names, &[(1, 5)]);
        assert_eq!(result, end("sequenceNames.size() != indices.length"));
        assert_eq!(files, "a.vcf.gz a.vcf.gz.tbi b.vcf");
        let (result, _) = run(names, &[(0, 5), (0, 6), (1, 7)]);
        let text = result.unwrap_err();
        assert!(
            text.starts_with("Feature start position 110 >= feature end position 92"),
            "{text}"
        );
        // Each of these has a creator of its own.
        for names in [
            ["a.vcf", "b.vcf.gz"],
            ["a.bcf", "b.vcf"],
            ["a.vcf.gz", "b.vcf.gz"],
        ] {
            assert_eq!(run(names, &[(0, 5), (1, 6), (0, 7)]).0, Ok(()), "{names:?}");
        }
    }
}
