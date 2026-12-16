//! Tee compressed BAM bytes to a native background indexer. The bounded pipe
//! applies backpressure without retaining the whole stream or any records
//! already indexed. Call close to join the worker and observe its errors.
#![allow(non_snake_case)]
use super::{
    util::BlockGunzipper, BAMFileReader, BAMIndexer, DefaultSAMRecordFactory, SAMRecord,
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

const BUFFER: usize = 64 * 1024;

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
        let mut index = BAMIndexer::fromFile(self.index, header).map_err(io::Error::other)?;
        for row in reader.getIterator().map_err(io::Error::other)? {
            let mut row = row.map_err(io::Error::other)?;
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
        reader.close().map_err(io::Error::other)
    }
}

struct PipeInput {
    incoming: Receiver<Vec<u8>>,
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
            let Ok(next) = self.incoming.recv() else {
                return Ok(0);
            };
            self.current = Cursor::new(next);
        }
    }
}
struct PipeOutput(SyncSender<Vec<u8>>);
impl Write for PipeOutput {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len().min(BUFFER);
        if n != 0 {
            self.0
                .send(data[..n].to_vec())
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Pipe closed"))?;
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct StreamInflatingIndexingOutputStream<W: Write> {
    output: Option<W>,
    pipe: Option<BufWriter<PipeOutput>>,
    worker: Option<JoinHandle<io::Result<()>>>,
}
impl<W: Write> StreamInflatingIndexingOutputStream<W> {
    pub fn new(output: W, indexPath: impl AsRef<Path>) -> io::Result<Self> {
        let (sender, incoming) = sync_channel(1);
        let input = PipeInput {
            incoming,
            current: Cursor::new(Vec::new()),
        };
        let indexer = Indexer::new(indexPath, input);
        let worker = thread::Builder::new()
            .name("BamIndexingThread".into())
            .spawn(move || indexer.run())?;
        Ok(Self {
            output: Some(output),
            pipe: Some(BufWriter::with_capacity(BUFFER, PipeOutput(sender))),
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
        if let Some(output) = &mut self.output {
            output.flush()?;
        }
        if let Some(pipe) = &mut self.pipe {
            pipe.flush()?;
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
        let transfer = self.pipe.take().map_or(Ok(()), |mut pipe| pipe.flush());
        let status = match self.worker.take() {
            Some(worker) => worker
                .join()
                .map_err(|_| io::Error::other("BAM indexing thread panicked"))?,
            None => Ok(()),
        };
        primary.and(status).and(transfer)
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
        self.pipe.as_mut().ok_or_else(closed)?.write_all(accepted)?;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Self::flush(self)
    }
}
impl<W: Write> Drop for StreamInflatingIndexingOutputStream<W> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
