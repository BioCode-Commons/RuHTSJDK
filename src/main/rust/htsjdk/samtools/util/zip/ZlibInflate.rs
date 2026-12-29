//! Clean-room unit 09b: zlib (through flate2) as the `java.util.zip.Inflater` below `GzipInput`.
//! Written from public documents and black-box observation of the JVM, without OpenJDK source.

use flate2::{Crc, Decompress, FlushDecompress, Status};
use java_behavior::stream_buffering::{Inflate, Inflated};

/// `new Inflater(true)` and `new CRC32()`.
#[derive(Debug)]
pub struct ZlibInflate {
    zlib: Decompress,
    crc: Crc,
}

impl ZlibInflate {
    pub fn new() -> Self {
        ZlibInflate {
            zlib: Decompress::new(false),
            crc: Crc::new(),
        }
    }
}

impl Default for ZlibInflate {
    fn default() -> Self {
        Self::new()
    }
}

impl Inflate for ZlibInflate {
    fn reset(&mut self) {
        self.zlib.reset(false);
    }

    fn inflate(&mut self, input: &[u8], output: &mut [u8]) -> Result<Inflated, String> {
        let (consumed, produced) = (self.zlib.total_in(), self.zlib.total_out());
        match self.zlib.decompress(input, output, FlushDecompress::None) {
            Ok(status) => Ok(Inflated {
                consumed: (self.zlib.total_in() - consumed) as usize,
                produced: (self.zlib.total_out() - produced) as usize,
                finished: status == Status::StreamEnd,
            }),
            // zlib gives each damage of the data a message, and the exception of the JVM has the same.
            Err(error) => Err(error.message().unwrap_or_default().to_string()),
        }
    }

    fn update_crc(&mut self, bytes: &[u8]) {
        self.crc.update(bytes);
    }

    fn take_crc(&mut self) -> u32 {
        let sum = self.crc.sum();
        self.crc.reset();
        sum
    }
}
