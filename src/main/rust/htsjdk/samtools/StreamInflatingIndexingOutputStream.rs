//! Tee compressed BAM bytes to a background indexer through a bounded pipe.
//!
//! As in Java, a failure of the indexer ends only its thread. The thread
//! reports the exception on stderr, and here also a warning that the index file
//! is not complete. The copy goes on as long as the pipe
//! can hold the bytes that nobody reads any more. Beyond that a write fails
//! with "Read end dead". An indexer that is done before the end of the copy,
//! because a block claims to be empty, closes its input: the next write fails
//! with "Pipe closed".
//!
//! Here the number of unread bytes alone decides between the two. If the index
//! file cannot be opened, the reader counts as one with a full buffer. In Java it
//! also matters how much the reader had taken into its own buffer and whether
//! a write began before its thread ended. The outcomes agreed in all runs where
//! the failing record was at the start of a further input file, in the block
//! that is compressed anew and then flushed, and where the index file could not
//! be opened. If it is within an input file, one side can complete the copy
//! where the other one fails, in either direction.
#![allow(non_snake_case)]
use super::{
    bam_file_reader::IndexFrame,
    cram::io::CRAMByteReader,
    util::{
        input_warnings, BlockCompressedStreamConstants as Bgzf, BlockGunzipper, RuntimeIOException,
    },
    BAMFileConstants, BAMFileReader, BAMIndexer, BAMRecord, DefaultSAMRecordFactory, Defaults,
    SAMFileHeader, SAMRecord, SamInputResource, SamReader, SamReaderFactory, SamStreams,
    ValidationStringency,
};
use crate::throwable::{throwable, Throwable};
use std::{
    collections::VecDeque,
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::{self, JoinHandle},
};

/// The worker accepts a stream of complete BAM bytes, including the header.
pub struct Indexer<R: Read> {
    index: PathBuf,
    stream: R,
}
impl<R: Read> Indexer<R> {
    pub fn new(index: impl AsRef<Path>, stream: R) -> Self {
        Self {
            index: index.as_ref().to_owned(),
            stream,
        }
    }
    pub fn run(self) -> io::Result<()> {
        self.run_with_advice().map_err(|failure| failure.error)
    }
    fn run_with_advice(self) -> Result<(), Failure> {
        const SORT: &str = "BuildBamIndex makes an index if the records are sorted by coordinate.";
        const REWRITE: &str = "HTSJDK does not recognize the output as BAM, because its first \
            block has an unusual header. Write it anew with \"samtools view -b\"; then \
            BuildBamIndex makes an index if the records are sorted by coordinate.";
        let mut stream = self.stream;
        let failure = |advice, opened| {
            move |error| Failure {
                error,
                advice,
                opened,
            }
        };
        let sort = failure(SORT, true);
        let first = Self::first_members(&mut stream).map_err(sort)?;
        let is_bam = SamStreams::isBAMFile(&mut CRAMByteReader::new(&first)).map_err(sort)?;
        let stream = Cursor::new(first).chain(stream);
        if is_bam {
            let (mut reader, header) = Self::open_bam(stream).map_err(sort)?;
            let index = BAMIndexer::fromFile(self.index, &header)
                .map_err(io::Error::other)
                .map_err(failure(SORT, false))?;
            Self::index_bam(&mut reader, index).map_err(sort)
        } else {
            Self::index_text(self.index, stream).map_err(failure(REWRITE, true))
        }
    }

    fn open_bam<'a>(stream: impl Read + 'a) -> io::Result<(BAMFileReader<'a>, Arc<SAMFileHeader>)> {
        // Without read-ahead, a failure leaves the stream at the end of the
        // block that holds the record.
        let mut reader = BAMFileReader::fromUnbufferedStream(
            stream,
            ValidationStringency::SILENT,
            Arc::new(DefaultSAMRecordFactory::new()),
            BlockGunzipper::getDefaultInflaterFactory(),
        )
        .map_err(io::Error::other)?;
        reader.enableFileSource(Some(Arc::new(())), true);
        reader.enableCrcChecking(false);
        let header = reader
            .sharedFileHeader()
            .ok_or_else(|| io::Error::other("Missing BAM header"))?;
        Ok((reader, header))
    }

    // Equivalence: EQH-INDEX-PROJECTION
    fn index_bam(reader: &mut BAMFileReader<'_>, mut index: BAMIndexer) -> io::Result<()> {
        let rows = reader.getIterator().map_err(io::Error::other)?;
        for frame in rows.index_frames() {
            let mut row = match frame.map_err(io::Error::other)? {
                IndexFrame::Projected(row) => {
                    index.processInput(&row).map_err(io::Error::other)?;
                    continue;
                }
                IndexFrame::Decoded(row) => row,
            };
            let first = match Self::process(&mut row, &mut index) {
                Ok(true) => continue,
                Ok(false) => None,
                Err(error) => Some(error),
            };
            // The messages name the record. Only a whole one, as the reader gives it, has all of that.
            let record = row.intoReaderRecord().map_err(io::Error::other)?;
            let again = index.processAlignment(&record).map_err(io::Error::other);
            if let Some(error) = again.err().or(first) {
                return Err(error);
            }
        }
        index.finish().map_err(io::Error::other)?;
        reader.close().map_err(io::Error::other)
    }

    /// Index a record without decoding more than its CIGAR. False: this has to be done with a whole
    /// record. Two operators can stand for a long CIGAR in a tag. If that cannot be decoded, the row
    /// keeps the two, and a second attempt would succeed.
    fn process(row: &mut BAMRecord, index: &mut BAMIndexer) -> io::Result<bool> {
        if !row.getReadUnmappedFlag() && row.getAlignmentStart() != SAMRecord::NO_ALIGNMENT_START {
            if row.getCigarLength().map_err(io::Error::other)? == 2 {
                return Ok(false);
            }
            row.getCigar().map_err(io::Error::other)?;
        }
        let done = index.processAlignment(row.encodingFields());
        done.map_err(io::Error::other).map(|()| true)
    }

    /// The bytes of the first BGZF members, enough for the four bytes that tell
    /// a BAM file, or what there is of them. Take no more than that.
    fn first_members(stream: &mut R) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut content = 0;
        while content < BAMFileConstants::BAM_MAGIC.len() {
            let start = bytes.len();
            let mut read_to = |bytes: &mut Vec<u8>, size: usize| {
                let missing = (start + size - bytes.len()) as u64;
                stream.by_ref().take(missing).read_to_end(bytes)
            };
            read_to(&mut bytes, Bgzf::BLOCK_HEADER_LENGTH)?;
            let field = start + Bgzf::BLOCK_LENGTH_OFFSET..start + Bgzf::BLOCK_HEADER_LENGTH;
            let Some(size) = bytes.get(field) else { break };
            let size = usize::from(u16::from_le_bytes([size[0], size[1]])) + 1;
            read_to(&mut bytes, size.max(Bgzf::BLOCK_HEADER_LENGTH))?;
            let Some(length) = bytes[start..].last_chunk::<4>() else {
                break;
            };
            content += u32::from_le_bytes(*length) as usize;
            let window = Bgzf::MAX_COMPRESSED_BLOCK_SIZE;
            // Nothing in the first member, or all that HTSJDK looks at.
            if content == 0 || bytes.len() >= window || bytes.len() - start < size {
                break;
            }
        }
        Ok(bytes)
    }

    /// Text or no data at all. The index is complete if there are no records.
    fn index_text(index: PathBuf, stream: impl Read) -> io::Result<()> {
        let mut factory = SamReaderFactory::makeDefault();
        let mut reader = factory
            .setValidationStringency(ValidationStringency::SILENT)
            .openResource(SamInputResource::ofInputStream(stream))
            .map_err(io::Error::other)?;
        let header = reader
            .getFileHeader()
            .ok_or_else(|| io::Error::other("Missing SAM header"))?;
        let mut index = BAMIndexer::fromFile(index, header).map_err(io::Error::other)?;
        for record in reader.iterator().map_err(io::Error::other)? {
            index
                .processAlignment(&record.map_err(io::Error::other)?)
                .map_err(io::Error::other)?;
        }
        index.finish().map_err(io::Error::other)
    }
}

struct Failure {
    error: io::Error,
    /// The way to an index of the same records.
    advice: &'static str,
    /// The index file was not what failed to open.
    opened: bool,
}

/// The unread bytes with which a write returns while the indexer runs.
const CAPACITY: usize = Defaults::NON_ZERO_BUFFER_SIZE as usize;

#[derive(Default)]
struct Pipe {
    chunks: VecDeque<Vec<u8>>,
    /// Bytes of the first chunk that have been read.
    offset: usize,
    unread: usize,
    /// Bytes that the reader has got so far.
    taken: usize,
    /// The reader has started.
    started: bool,
    /// No more input, or no more reader.
    closed: bool,
    /// The reader has all that it wants.
    finished: bool,
    /// The copy failed, so that its bytes are no complete file.
    abandoned: bool,
}
type SharedPipe = Arc<(Mutex<Pipe>, Condvar)>;

fn lock(pipe: &SharedPipe) -> MutexGuard<'_, Pipe> {
    pipe.0.lock().unwrap_or_else(|e| e.into_inner())
}
fn close(pipe: &SharedPipe) {
    lock(pipe).closed = true;
    pipe.1.notify_all();
}

struct PipeInput(SharedPipe);
impl Read for PipeInput {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        // HTSJDK fills a window of the largest block size to find out the file
        // type. If the copy fails before that, there is no index file yet.
        const WINDOW: usize = Bgzf::MAX_COMPRESSED_BLOCK_SIZE;
        let guard = lock(&self.0);
        let least = if guard.started { 1 } else { WINDOW };
        let mut pipe = self
            .0
             .1
            .wait_while(guard, |p| p.unread < least && !p.closed)
            .unwrap_or_else(|e| e.into_inner());
        if pipe.abandoned && pipe.unread < least {
            // The texts that a Java program shows before and after its first read.
            let text = match pipe.started {
                false => "Pipe broken",
                true => "Write end dead",
            };
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, text));
        }
        pipe.started = true;
        let start = pipe.offset;
        let Some(chunk) = pipe.chunks.front() else {
            return Ok(0);
        };
        let n = dst.len().min(chunk.len() - start);
        dst[..n].copy_from_slice(&chunk[start..start + n]);
        if start + n == chunk.len() {
            pipe.chunks.pop_front();
            pipe.offset = 0;
        } else {
            pipe.offset += n;
        }
        let full = pipe.unread > CAPACITY;
        pipe.unread -= n;
        pipe.taken += n;
        // The writer waits for this only. Each other wake-up would cost two changes of the thread.
        if full && pipe.unread <= CAPACITY {
            drop(pipe);
            self.0 .1.notify_all();
        }
        Ok(n)
    }
}
impl Drop for PipeInput {
    /// Otherwise the pipe closes when it is known how the indexer has ended.
    fn drop(&mut self) {
        if thread::panicking() {
            close(&self.0);
        }
    }
}

pub struct StreamInflatingIndexingOutputStream<W: Write> {
    output: Option<W>,
    close_output: fn(&mut W) -> io::Result<()>,
    pipe: SharedPipe,
    index: PathBuf,
    /// Ends with the advice for an index that was not completed.
    worker: Option<JoinHandle<Option<&'static str>>>,
}
/// An exception and its causes as the JVM prints them, without stack frames.
fn with_causes(thrown: &dyn Throwable) -> String {
    let mut text = thrown.toString();
    let mut last = thrown.getMessage();
    let mut source = thrown.source();
    while let Some(error) = source {
        // An io::Error and the exception that it carries are one.
        if let Some(cause) = throwable(error).filter(|cause| cause.getMessage() != last) {
            text.push_str("\nCaused by: ");
            text.push_str(&cause.toString());
            last = cause.getMessage();
        }
        source = error.source();
    }
    text
}
/// Returns the advice for an index that was not completed.
fn run_indexer(indexer: Indexer<PipeInput>, pipe: &SharedPipe) -> Option<&'static str> {
    let result = indexer.run_with_advice();
    if result.as_ref().is_err_and(|failure| !failure.opened) {
        // HTSJDK's reader has filled its buffer when it opens the index file.
        let mut pipe = lock(pipe);
        let ahead = CAPACITY.saturating_sub(pipe.taken);
        pipe.unread = pipe.unread.saturating_sub(ahead);
    }
    lock(pipe).finished = result.is_ok();
    close(pipe);
    let Failure { error, advice, .. } = result.err()?;
    let text = match throwable(&error) {
        Some(thrown) => with_causes(thrown),
        // BinaryCodec wraps the error of the pipe.
        None if error.kind() == io::ErrorKind::BrokenPipe => {
            let cause = format!("java.io.IOException: {error}");
            format!("htsjdk.samtools.util.RuntimeIOException: {cause}\nCaused by: {cause}")
        }
        None => error.to_string(),
    };
    crate::err_println!("Exception in thread \"BamIndexingThread\" {text}");
    Some(advice)
}
impl<W: Write> StreamInflatingIndexingOutputStream<W> {
    pub fn new(output: W, indexPath: impl AsRef<Path>) -> io::Result<Self> {
        Self::closing(output, Write::flush, indexPath.as_ref())
    }
    /// With what has to be done to close the output.
    pub(super) fn closing(
        output: W,
        close_output: fn(&mut W) -> io::Result<()>,
        indexPath: &Path,
    ) -> io::Result<Self> {
        let pipe = SharedPipe::default();
        let indexer = Indexer::new(indexPath, PipeInput(pipe.clone()));
        let end = pipe.clone();
        let worker = thread::Builder::new()
            .name("BamIndexingThread".into())
            .spawn(move || run_indexer(indexer, &end))?;
        Ok(Self {
            output: Some(output),
            close_output,
            pipe,
            index: indexPath.to_owned(),
            worker: Some(worker),
        })
    }
    pub fn writeByte(&mut self, b: i32) -> io::Result<()> {
        self.write(&[b as u8])
    }
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        Write::write_all(self, data)
    }
    pub fn writeRange(&mut self, data: &[u8], offset: i32, length: i32) -> io::Result<()> {
        let bytes = data
            .get(offset as usize..)
            .and_then(|tail| tail.get(..length as usize))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Input buffer too short"))?;
        self.write(bytes)
    }
    pub fn flush(&mut self) -> io::Result<()> {
        self.output.as_mut().map_or(Ok(()), Write::flush)
    }
    /// Close the output, deliver the last bytes, then join. A failure of the
    /// indexer has been reported by its thread and is not returned.
    ///
    /// If the output cannot be closed, HTSJDK leaves the pipe open. Then the
    /// indexer fails like that of an abandoned copy, unless it has already
    /// found the empty block at the end of the BAM file.
    pub fn close(&mut self) -> io::Result<()> {
        let close_output = self.close_output;
        let primary = self
            .output
            .take()
            .map_or(Ok(()), |mut output| close_output(&mut output));
        self.finish(primary)
    }
    fn finish(&mut self, primary: io::Result<()>) -> io::Result<()> {
        if primary.is_err() {
            lock(&self.pipe).abandoned = true;
        }
        close(&self.pipe);
        if let Some(worker) = self.worker.take() {
            let advice = worker
                .join()
                .map_err(|_| io::Error::other("BAM indexing thread panicked"))?;
            // If the copy failed, the command says so itself.
            if let (Some(advice), Ok(()), false) = (advice, &primary, lock(&self.pipe).abandoned) {
                let state = if self.index.exists() {
                    "was not completed. Do not use it."
                } else {
                    "was not written."
                };
                let problem = format!("{state} {advice}");
                input_warnings::warn(&self.index.to_string_lossy(), &problem);
            }
        }
        primary
    }
}
impl<W: Write> Write for StreamInflatingIndexingOutputStream<W> {
    /// Accept all of `data`, or fail after it has reached the output.
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let closed = || io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed");
        self.output.as_mut().ok_or_else(closed)?.write_all(data)?;
        if data.is_empty() {
            return Ok(0);
        }
        let broken = |text| {
            let cause = io::Error::new(io::ErrorKind::BrokenPipe, text);
            io::Error::other(RuntimeIOException::withCause(cause))
        };
        let mut pipe = lock(&self.pipe);
        if pipe.finished {
            return Err(broken("Pipe closed"));
        }
        pipe.unread += data.len();
        if !pipe.closed {
            pipe.chunks.push_back(data.to_vec());
            self.pipe.1.notify_all();
            pipe = self
                .pipe
                .1
                .wait_while(pipe, |p| p.unread > CAPACITY && !p.closed)
                .unwrap_or_else(|e| e.into_inner());
        }
        if pipe.unread > CAPACITY {
            return Err(broken(match pipe.finished {
                true => "Pipe closed",
                false => "Read end dead",
            }));
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Self::flush(self)
    }
}
impl<W: Write> Drop for StreamInflatingIndexingOutputStream<W> {
    /// Without a preceding close, the indexer fails instead of completing an
    /// index of the part that was copied.
    fn drop(&mut self) {
        if self.worker.is_some() {
            lock(&self.pipe).abandoned = true;
        }
        // The output is not closed as after a complete copy, which can have a digest file.
        let primary = self
            .output
            .take()
            .map_or(Ok(()), |mut output| output.flush());
        let _ = self.finish(primary);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{BAMFileWriter, SAMException, SAMFileWriterFactory, SortOrder},
        *,
    };
    use crate::system_err::capture::printed;

    /// The first member has 0x7878 + 1 bytes and does not decode. The indexer
    /// reads that much and fails. The rest stays unread.
    fn copy(size: usize) -> (io::Result<()>, usize) {
        let index = std::env::temp_dir().join(format!("dead-reader-{}", std::process::id()));
        let mut output = Vec::new();
        let mut tee = StreamInflatingIndexingOutputStream::new(&mut output, index).unwrap();
        let mut bytes = vec![b'x'; size];
        bytes[..Bgzf::BLOCK_LENGTH_OFFSET].copy_from_slice(&Bgzf::GZIP_BLOCK_PREAMBLE);
        let result = bytes.chunks(1000).try_for_each(|part| tee.write(part));
        let result = result.and(tee.close());
        drop(tee);
        (result, output.len())
    }
    #[test]
    fn the_thread_prints_each_cause_once() {
        let class = "java.io.EOFException";
        let cause = RuntimeIOException::checked_of(io::ErrorKind::UnexpectedEof, class, None);
        let inner = RuntimeIOException::withCause(cause);
        let outer = SAMException::withMessageAndCause("no index", io::Error::other(inner));
        let lines = [
            "htsjdk.samtools.SAMException: no index",
            "Caused by: htsjdk.samtools.util.RuntimeIOException: java.io.EOFException",
            "Caused by: java.io.EOFException",
        ];
        assert_eq!(with_causes(&outer), lines.join("\n"));
    }
    /// What the thread prints when it indexes these lines, after a header with two references.
    fn failure(name: &str, lines: &str) -> String {
        let sam = "@HD\tVN:1.6\tSO:unsorted\n@SQ\tSN:one\tLN:99\n@SQ\tSN:two\tLN:99\n".to_owned();
        let input = SamInputResource::ofInputStream(Cursor::new(sam + lines));
        let mut reader = SamReaderFactory::make().openResource(input).unwrap();
        let records = reader.iterator().unwrap().map(|record| record.unwrap());
        let records: Vec<_> = records.collect();
        let mut bam = Vec::new();
        let header = records[0].sharedHeader().unwrap().clone();
        let writer = SAMFileWriterFactory::new();
        let mut writer = writer
            .makeBAMWriterBorrowed(header, true, &mut bam)
            .unwrap();
        for record in records {
            writer.addAlignment(record).unwrap();
        }
        writer.close().unwrap();
        drop(writer);
        let index = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let error = Indexer::new(&index, Cursor::new(bam)).run().unwrap_err();
        std::fs::remove_file(index).unwrap();
        with_causes(throwable(&error).unwrap())
    }
    #[test]
    fn a_record_out_of_order_is_named_by_the_exception_and_by_its_cause() {
        let record = "b\t0\tone\t7\t9\t2M\t*\t0\t0\tGT\tII";
        let lines = format!("a\t0\ttwo\t5\t9\t2M\t*\t0\t0\tAC\tII\n{record}\n");
        let class = "htsjdk.samtools.SAMException";
        let first = format!("{class}: Exception creating BAM index for record {record}");
        let cause = "Unexpected reference 0 when constructing index for 1 for record";
        assert_eq!(
            failure("out-of-order", &lines),
            format!("{first}\nCaused by: {class}: {cause} {record}")
        );
    }
    /// Observed with HTSJDK: the message has the CIGAR that the record holds in place of a long one.
    #[test]
    fn a_long_cigar_that_cannot_be_read_is_a_cause() {
        let record = "a\t0\tone\t5\t9\t2S9N\t*\t0\t0\tAC\tII\tCG:Z:2M";
        let cause = "java.lang.ClassCastException: class java.lang.String cannot be cast to \
            class [I (java.lang.String and [I are in module java.base of loader 'bootstrap')";
        assert_eq!(
            failure("long-cigar", &format!("{record}\n")),
            format!(
                "htsjdk.samtools.SAMException: Exception creating BAM index for record \
                {record}\nCaused by: {cause}"
            )
        );
    }
    #[test]
    fn an_indexer_that_is_done_stops_the_copy_at_once() {
        let mut bam = Vec::new();
        let writer = SAMFileWriterFactory::new();
        let header = SAMFileHeader::new();
        let mut writer = writer.makeBAMWriterBorrowed(header, true, &mut bam);
        writer.as_mut().unwrap().close().unwrap();
        drop(writer);
        // The empty block at the end of a BAM file ends the input of the indexer.
        let index = std::env::temp_dir().join(format!("done-reader-{}", std::process::id()));
        let mut output = Vec::new();
        let mut tee = StreamInflatingIndexingOutputStream::new(&mut output, &index).unwrap();
        tee.write(&bam).unwrap();
        // The window of the file that tells its type
        tee.write(&[0; Bgzf::MAX_COMPRESSED_BLOCK_SIZE]).unwrap();
        let result = (0..1000).try_for_each(|_| {
            thread::sleep(std::time::Duration::from_millis(10));
            tee.write(&bam)
        });
        assert_eq!(
            result.unwrap_err().to_string(),
            "java.io.IOException: Pipe closed"
        );
        tee.close().unwrap();
        std::fs::remove_file(index).unwrap();
    }
    #[test]
    fn a_dead_indexer_stops_the_copy_only_when_the_pipe_is_full() {
        assert!(matches!(copy(100_000), (Ok(()), 100_000)));
        let (result, written) = copy(200_000);
        assert_eq!(
            result.unwrap_err().to_string(),
            "java.io.IOException: Read end dead"
        );
        assert_eq!(written, (30_841 + 131_072_usize).next_multiple_of(1000));
    }

    /// A header whose blocks take at least `size` bytes.
    fn header(size: usize) -> Vec<u8> {
        let mut header = SAMFileHeader::new();
        header.setSortOrder(SortOrder::coordinate);
        let mut bytes = Vec::new();
        BAMFileWriter::writeHeader(&mut bytes, &header).unwrap();
        if bytes.len() < size {
            let mut state = 1u32;
            let text = (0..2 * size).map(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
                char::from(b'0' + (state >> 24) as u8 % 64)
            });
            header.addComment(&text.collect::<String>());
            bytes.clear();
            BAMFileWriter::writeHeader(&mut bytes, &header).unwrap();
        }
        assert!(bytes.len() >= size);
        bytes
    }
    #[test]
    fn primary_failure_preserves_an_index_open_error() {
        let mut data = header(0);
        data.resize(Bgzf::MAX_COMPRESSED_BLOCK_SIZE, 0);
        let index = std::env::temp_dir();
        let close = |_: &mut io::Sink| panic!("incomplete copy");
        let mut tee =
            StreamInflatingIndexingOutputStream::closing(io::sink(), close, &index).unwrap();
        tee.write(&data).unwrap();
        drop(tee);
        // The same pipe, with an indexer on this thread
        let pipe = SharedPipe::default();
        *lock(&pipe) = Pipe {
            unread: data.len(),
            chunks: [data].into(),
            closed: true,
            abandoned: true,
            ..Default::default()
        };
        let indexer = Indexer::new(&index, PipeInput(pipe.clone()));
        let (advice, text) = printed(|| run_indexer(indexer, &pipe));
        assert!(advice.is_some());
        let start = "Exception in thread \"BamIndexingThread\" htsjdk.samtools.SAMException: \
            Exception opening output file";
        assert!(text.starts_with(start), "{text}");
    }
    #[test]
    fn failed_flush_does_not_release_the_index_tail() {
        struct Fail;
        impl Write for Fail {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::other("flush failed"))
            }
        }
        let dir = std::env::temp_dir().join(format!("bam-flush-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let index = dir.join("old.bai");
        std::fs::write(&index, b"old").unwrap();
        let mut out = StreamInflatingIndexingOutputStream::new(Fail, &index).unwrap();
        out.write(&header(0)).unwrap();
        assert_eq!(out.close().unwrap_err().to_string(), "flush failed");
        out.close().unwrap();
        drop(out);
        assert_eq!(std::fs::read(&index).unwrap(), b"old");
        std::fs::remove_file(&index).unwrap();

        // If a complete header has already reached the worker, cancellation
        // must not finalize a valid-looking header-only BAI.
        let mut out = StreamInflatingIndexingOutputStream::new(Fail, &index).unwrap();
        out.write(&header(Bgzf::MAX_COMPRESSED_BLOCK_SIZE)).unwrap();
        assert_eq!(out.close().unwrap_err().to_string(), "flush failed");
        assert!(std::fs::metadata(&index).unwrap().len() <= 8);
        std::fs::remove_file(&index).unwrap();

        // The empty block at the end of the file is all that the index waits for.
        let mut out = StreamInflatingIndexingOutputStream::new(Fail, &index).unwrap();
        out.write(&header(Bgzf::MAX_COMPRESSED_BLOCK_SIZE)).unwrap();
        out.write(&Bgzf::EMPTY_GZIP_BLOCK).unwrap();
        assert_eq!(out.close().unwrap_err().to_string(), "flush failed");
        assert!(std::fs::metadata(&index).unwrap().len() > 8);
        std::fs::remove_file(index).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
