//! Tee compressed BAM bytes to a native background indexer. The bounded pipe
//! applies backpressure without retaining the whole stream or any records
//! already indexed. Call close to join the worker and observe its errors.
#![allow(non_snake_case)]
use super::{
    bam_file_reader::IndexFrame,
    util::{BlockCompressedStreamConstants, BlockGunzipper},
    BAMFileReader, BAMIndexer, DefaultSAMRecordFactory, SAMException, SAMRecord,
    ValidationStringency,
};
use std::{
    io::{self, BufWriter, Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc,
    },
    thread::{self, JoinHandle},
};

// SamStreams.isBAMFile reads this much before the Java worker can
// start indexing, or needs end-of-stream to recognize a shorter BAM.
const BUFFER: usize = BlockCompressedStreamConstants::MAX_COMPRESSED_BLOCK_SIZE;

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
        match self.build()? {
            Some(error) => Err(io::Error::other(error)),
            None => Ok(()),
        }
    }
    // In a block copy the Java index worker reports constructor failures
    // independently of the primary stream. A subsequent write to its closed
    // pipe still fails. Direct indexing continues to propagate the error.
    fn build(self) -> io::Result<Option<SAMException>> {
        let mut reader = BAMFileReader::fromInputStream(
            self.stream,
            None,
            false,
            ValidationStringency::SILENT,
            Arc::new(DefaultSAMRecordFactory::new()),
            BlockGunzipper::getDefaultInflaterFactory(),
        )
        .map_err(io::Error::other)?;
        reader.enableFileSource(Some(Arc::new(())), true);
        reader.enableCrcChecking(false);
        let header = reader
            .getFileHeader()
            .ok_or_else(|| io::Error::other("Missing BAM header"))?;
        let mut index = match BAMIndexer::fromFile(self.index, header) {
            Ok(index) => index,
            Err(e) => return Ok(Some(e)),
        };
        for frame in reader
            .getIterator()
            .map_err(io::Error::other)?
            .index_frames()
        {
            let mut row = match frame.map_err(io::Error::other)? {
                IndexFrame::Projected(row) => {
                    index.processInput(&row).map_err(io::Error::other)?;
                    continue;
                }
                IndexFrame::Decoded(row) => row,
            };
            if !row.getReadUnmappedFlag()
                && row.getAlignmentStart() != SAMRecord::NO_ALIGNMENT_START
            {
                row.getCigar().map_err(io::Error::other)?;
            }
            index
                .processAlignment(row.encodingFields())
                .map_err(io::Error::other)?;
        }
        index.finish().map_err(io::Error::other)?;
        reader.close().map_err(io::Error::other)?;
        Ok(None)
    }
}

fn aborted() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "BAM output aborted")
}

struct PipeInput {
    incoming: Receiver<Option<Vec<u8>>>,
    cancelled: bool,
    current: Cursor<Vec<u8>>,
}
impl Read for PipeInput {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        loop {
            let n = self.current.read(dst)?;
            if n != 0 {
                return Ok(n);
            }
            match self.incoming.recv() {
                Ok(Some(next)) => self.current = Cursor::new(next),
                Err(_) => return Ok(0),
                // A failed copy can end exactly on a BGZF boundary. Do
                // not let the indexer mistake that prefix for a full BAM.
                Ok(None) => {
                    self.cancelled = true;
                    return Err(aborted());
                }
            }
        }
    }
}
struct PipeOutput {
    sender: SyncSender<Option<Vec<u8>>>,
    started: bool,
    copy_mode: bool,
    pending: Option<Vec<u8>>,
}
impl PipeOutput {
    fn send(&self, bytes: Vec<u8>) -> io::Result<()> {
        self.sender
            .send(Some(bytes))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Pipe closed"))
    }
}
impl Write for PipeOutput {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data
            .len()
            .min(super::Defaults::NON_ZERO_BUFFER_SIZE as usize);
        if n != 0 {
            // In copy mode the channel is synchronous. Retain one full
            // transfer as the producer's pipe buffer. On the next write
            // the consumer must take it before the producer can proceed.
            self.flush()?;
            let bytes = data[..n].to_vec();
            if self.copy_mode && n == super::Defaults::NON_ZERO_BUFFER_SIZE as usize {
                self.pending = Some(bytes);
            } else {
                self.send(bytes)?;
            }
            self.started = true;
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        if let Some(chunk) = self.pending.take() {
            self.send(chunk)?;
        }
        Ok(())
    }
}

pub struct StreamInflatingIndexingOutputStream<W: Write> {
    output: Option<W>,
    pipe: Option<BufWriter<PipeOutput>>,
    worker: Option<JoinHandle<io::Result<Option<SAMException>>>>,
    block_copy: bool,
}
impl<W: Write> StreamInflatingIndexingOutputStream<W> {
    pub fn new(output: W, indexPath: impl AsRef<Path>) -> io::Result<Self> {
        Self::open(output, indexPath.as_ref(), false)
    }
    fn open(output: W, indexPath: &Path, block_copy: bool) -> io::Result<Self> {
        let (sender, incoming) = sync_channel(usize::from(!block_copy));
        let mut input = PipeInput {
            cancelled: false,
            incoming,
            current: Cursor::new(Vec::new()),
        };
        let path = indexPath.to_owned();
        let worker = thread::Builder::new()
            .name("BamIndexingThread".into())
            .spawn(move || {
                let result = Indexer::new(path, &mut input).build();
                // Only translate an error caused by reading the cancellation.
                // Preserve any earlier failure, including a failed BAI open.
                if input.cancelled {
                    Err(aborted())
                } else {
                    result
                }
            })?;
        // Java uses a full transfer buffer for the indexing pipe. A final
        // partial transfer can still be accepted before the worker exits.
        let capacity = if block_copy {
            super::Defaults::NON_ZERO_BUFFER_SIZE as usize
        } else {
            BUFFER
        };
        Ok(Self {
            output: Some(output),
            pipe: Some(BufWriter::with_capacity(
                capacity,
                PipeOutput {
                    sender,
                    started: false,
                    copy_mode: block_copy,
                    pending: None,
                },
            )),
            worker: Some(worker),
            block_copy,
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
        if let Some(output) = &mut self.output {
            output.flush()?;
        }
        // Recompressing a header flushes the primary stream. Retain the
        // bounded index tail until the primary (including its MD5) closes.
        if !self.block_copy {
            if let Some(pipe) = &mut self.pipe {
                pipe.flush()?;
            }
        }
        Ok(())
    }
    /// Release the output, deliver the last buffered bytes, then join. A
    /// failed worker returns its decoding or indexing error to the caller.
    pub fn close(&mut self) -> io::Result<()> {
        let primary = self
            .output
            .take()
            .map_or(Ok(()), |mut output| output.flush());
        if let Err(error) = primary {
            self.cancel_index();
            return Err(error);
        }
        match self.finish_index()? {
            Some(error) => Err(io::Error::other(error)),
            None => Ok(()),
        }
    }

    fn cancel_index(&mut self) -> io::Error {
        if let Some(pipe) = self.pipe.take() {
            // Discard the buffered tail without flushing it on drop.
            let (out, _) = pipe.into_parts();
            let _ = out.sender.send(None);
        }
        match self.finish_index() {
            Ok(Some(error)) => io::Error::other(error),
            Err(error) => error,
            Ok(None) => aborted(),
        }
    }

    fn finish_index(&mut self) -> io::Result<Option<SAMException>> {
        let transfer = self.pipe.take().map_or(Ok(()), |mut pipe| pipe.flush());
        if let Some(worker) = self.worker.take() {
            if let Some(error) = worker
                .join()
                .map_err(|_| io::Error::other("BAM indexing thread panicked"))??
            {
                return Ok(Some(error));
            }
        }
        transfer?;
        Ok(None)
    }

    /// Returns true only if the index was written. Report on the calling
    /// thread so a caller can retain the failure without intercepting stderr.
    pub(super) fn copy(
        output: W,
        path: &Path,
        action: impl FnOnce(&mut dyn Write) -> io::Result<()>,
        close: impl FnOnce(W) -> io::Result<()>,
        report: impl FnOnce(&Path, io::Error),
    ) -> io::Result<bool> {
        let mut writer = Self::open(output, path, true)?;
        let copied = action(&mut writer);
        let started = writer
            .pipe
            .as_ref()
            .is_none_or(|p| p.get_ref().started || p.buffer().len() >= BUFFER);
        let abort = copied.is_err() || !started;
        let result = copied.and_then(|()| {
            close(
                writer
                    .output
                    .take()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))?,
            )
        });
        if let Err(error) = result {
            if abort {
                report(path, writer.cancel_index());
            } else {
                // An active indexer can finish a fully copied BAM even
                // when creating the digest subsequently failed.
                match writer.finish_index() {
                    Ok(Some(e)) => report(path, io::Error::other(e)),
                    Err(e) => report(path, e),
                    Ok(None) => {}
                }
            }
            return Err(error);
        }
        match writer.finish_index()? {
            Some(error) => {
                report(path, io::Error::other(error));
                Ok(false)
            }
            None => Ok(true),
        }
    }
}
impl<W: Write> Write for StreamInflatingIndexingOutputStream<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let closed = || io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed");
        let output = self.output.as_mut().ok_or_else(closed)?;
        let count = output.write(data)?;
        let accepted = data
            .get(..count)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid write count"))?;
        // Java writes the BAM first. If the active index worker has
        // stopped, a subsequent pipe write fails the copy. An error seen
        // only after the final write is reported by the worker on close.
        let pipe = self.pipe.as_mut().ok_or_else(closed)?;
        if self.block_copy && !pipe.buffer().is_empty() && pipe.get_ref().pending.is_some() {
            // A full transfer and its tail occupy both sides of the pipe.
            // Deliver them before accepting another write, even a short
            // terminator. Otherwise a dead reader is hidden until close.
            pipe.flush()?;
        }
        pipe.write_all(accepted)?;
        // SamStreams can recognize the first BAM member after BUFFER bytes.
        // Do not defer a possible index creation error past cancellation of
        // the primary output just because the next transfer has not started.
        if self.block_copy && !pipe.get_ref().started && pipe.buffer().len() >= BUFFER {
            pipe.flush()?;
        }
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Self::flush(self)
    }
}
impl<W: Write> Drop for StreamInflatingIndexingOutputStream<W> {
    fn drop(&mut self) {
        if self.block_copy && self.worker.is_some() {
            // A caller-provided iterator or sink unwound during the copy.
            self.cancel_index();
        } else {
            let _ = self.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{BAMFileWriter, SAMFileHeader, SortOrder};
    use std::fs;

    fn header() -> Vec<u8> {
        let mut h = SAMFileHeader::new();
        h.setSortOrder(SortOrder::coordinate);
        let mut bytes = Vec::new();
        BAMFileWriter::writeHeader(&mut bytes, &h).unwrap();
        bytes
    }

    #[test]
    fn primary_failure_preserves_an_index_open_error() {
        let mut data = header();
        data.resize(BUFFER, 0);
        let mut reported = None;
        let err = StreamInflatingIndexingOutputStream::copy(
            io::sink(),
            &std::env::temp_dir(),
            |out| {
                out.write_all(&data)?;
                Err(io::Error::other("copy failed"))
            },
            |_| panic!("incomplete copy"),
            |_, error| reported = Some(error),
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "copy failed");
        let error = reported.unwrap();
        assert!(error.get_ref().unwrap().is::<SAMException>());
        assert!(error
            .to_string()
            .starts_with("Exception opening output file"));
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
        fs::create_dir(&dir).unwrap();
        let index = dir.join("old.bai");
        fs::write(&index, b"old").unwrap();
        let mut out = StreamInflatingIndexingOutputStream::new(Fail, &index).unwrap();
        out.write(&header()).unwrap();
        assert_eq!(out.close().unwrap_err().to_string(), "flush failed");
        out.close().unwrap();
        drop(out);
        assert_eq!(fs::read(&index).unwrap(), b"old");
        fs::remove_file(&index).unwrap();

        // If a complete BGZF member has already reached the worker,
        // cancellation must not finalize a valid-looking header-only BAI.
        let mut out = StreamInflatingIndexingOutputStream::new(Fail, &index).unwrap();
        out.write(&header()).unwrap();
        out.pipe.as_mut().unwrap().flush().unwrap();
        assert_eq!(out.close().unwrap_err().to_string(), "flush failed");
        assert!(fs::metadata(&index).unwrap().len() <= 8);
        fs::remove_file(index).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
