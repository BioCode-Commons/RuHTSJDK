//! GZIP writer with an explicit compression level and output buffer size.
#![allow(non_snake_case)]

use flate2::{write::GzEncoder, Compression};
use java_behavior::stream_buffering::DEFLATER_BUFFER_SIZE;
use std::io::{self, Write};

/// Bound individual compressed-output writes by the requested buffer size.
struct Output<W> {
    sink: Option<W>,
    size: usize,
}

impl<W: Write> Write for Output<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match &mut self.sink {
            Some(sink) => sink.write(&data[..data.len().min(self.size)]),
            None => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sink.as_mut().ok_or(io::ErrorKind::BrokenPipe)?.flush()
    }
}

pub struct CustomGzipOutputStream<W: Write> {
    encoder: Option<GzEncoder<Output<W>>>,
    finished: bool,
}

impl<W: Write> CustomGzipOutputStream<W> {
    pub fn new(output: W, compression_level: i32) -> io::Result<Self> {
        Self::withBufferSize(output, DEFLATER_BUFFER_SIZE as i32, compression_level)
    }

    pub fn withBufferSize(output: W, buffer_size: i32, compression_level: i32) -> io::Result<Self> {
        if buffer_size <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "buffer size <= 0",
            ));
        }
        let level = match compression_level {
            -1 => Compression::default(),
            0..=9 => Compression::new(compression_level as u32),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid compression level",
                ))
            }
        };
        let sink = Output {
            sink: Some(output),
            size: buffer_size as usize,
        };
        let mut encoder = GzEncoder::new(sink, level);
        // GZIPOutputStream emits a header during construction.
        let accepted = encoder.write(&[]).inspect_err(|_| {
            encoder.get_mut().sink.take();
        })?;
        debug_assert_eq!(accepted, 0);
        Ok(Self {
            encoder: Some(encoder),
            finished: false,
        })
    }

    fn encoder(&mut self) -> io::Result<&mut GzEncoder<Output<W>>> {
        self.encoder
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))
    }

    pub fn writeByte(&mut self, byte: i32) -> io::Result<()> {
        self.write(&[byte as u8])
    }

    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        if self.finished {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "write beyond end of stream",
            ));
        }
        self.encoder()?.write_all(data)
    }

    pub fn writeRange(&mut self, data: &[u8], offset: i32, length: i32) -> io::Result<()> {
        let slice = data
            .get(offset as usize..)
            .and_then(|s| s.get(..length as usize))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "IndexOutOfBoundsException")
            })?;
        self.write(slice)
    }

    /// The Java constructor disables syncFlush. Flush only the wrapped sink.
    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(encoder) = &mut self.encoder {
            encoder.get_mut().flush()?;
        }
        Ok(())
    }

    /// Write the trailer and keep the underlying stream open.
    pub fn finish(&mut self) -> io::Result<()> {
        if !self.finished {
            if let Err(error) = self.encoder()?.try_finish() {
                self.abort();
                return Err(error);
            }
            self.finished = true;
        }
        Ok(())
    }

    /// Release the sink without emitting pending data or a gzip trailer.
    pub fn abort(&mut self) {
        if let Some(mut encoder) = self.encoder.take() {
            // Both flate2 layers may try to finish on drop. Disconnect
            // the sink before either destructor runs.
            encoder.get_mut().sink.take();
        }
    }

    pub fn close(&mut self) -> io::Result<()> {
        self.finish()?;
        self.flush()?;
        self.encoder = None;
        Ok(())
    }
}

impl<W: Write> Write for CustomGzipOutputStream<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Self::write(self, data)?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Self::flush(self)
    }
}
