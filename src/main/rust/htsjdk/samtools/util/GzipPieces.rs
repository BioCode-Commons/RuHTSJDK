//! One RFC 1952 member from independently compressed raw DEFLATE blocks.
//! Only the calling thread touches a sink, including when outputs share a queue.

use super::parallelism::{self, Ordered};
use flate2::{Compress, Compression, Crc, FlushCompress, Status};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

const WINDOW: usize = 32 * 1024;
const SIZE: usize = 256 * 1024;

// Equivalence: EQH-GZIP-OUTPUT
struct Piece {
    input: Vec<u8>,
    output: Vec<u8>,
    level: Compression,
    crc: Crc,
}
impl Piece {
    fn new(level: Compression) -> Self {
        Self {
            input: Vec::new(),
            output: Vec::new(),
            level,
            crc: Crc::new(),
        }
    }

    fn compress(&mut self, history: usize, last: bool) -> io::Result<()> {
        // A reset encoder does not repeat the bytes of a new one at every level,
        // and after an unfinished stream its output can be unreadable (level 1).
        // Reuse only the byte buffers, never a previous job's matcher.
        let mut encoder = Compress::new(self.level, false);
        self.output.clear();
        self.crc.reset();
        let (dictionary, data) = self.input.split_at(history);
        if !dictionary.is_empty() {
            encoder.set_dictionary(dictionary)?;
        }
        self.output.reserve(data.len() + data.len() / 8 + 1024);
        self.crc.update(data);
        let before = encoder.total_in();
        let flush = if last {
            FlushCompress::Finish
        } else {
            FlushCompress::Sync
        };
        let status = encoder.compress_vec(data, &mut self.output, flush)?;
        // Leave ample space for the sync marker even on incompressible data.
        if encoder.total_in() - before != data.len() as u64
            || self.output.len() == self.output.capacity()
            || if last {
                status != Status::StreamEnd
            } else {
                status != Status::Ok || !self.output.ends_with(&[0, 0, 255, 255])
            }
        {
            return Err(io::Error::other("incomplete gzip piece"));
        }
        Ok(())
    }
}

struct Target<W> {
    file: W,
    crc: Crc,
    failure: Option<io::Error>,
}
impl<W: Write> Target<W> {
    fn accept(&mut self, piece: &Piece, result: io::Result<()>) {
        if self.failure.is_none() {
            self.failure = result.and_then(|_| self.emit(piece)).err();
        }
    }

    fn check(&self) -> io::Result<()> {
        match &self.failure {
            Some(e) => Err(e
                .raw_os_error()
                .map(io::Error::from_raw_os_error)
                .unwrap_or_else(|| io::Error::new(e.kind(), e.to_string()))),
            None => Ok(()),
        }
    }

    fn emit(&mut self, piece: &Piece) -> io::Result<()> {
        self.crc.combine(&piece.crc);
        for block in piece.output.chunks(WINDOW) {
            self.file.write_all(block)?;
        }
        Ok(())
    }
}

struct Queue<W> {
    jobs: Ordered<(Piece, io::Result<()>)>,
    recipients: VecDeque<Arc<Mutex<Target<W>>>>,
    free: Vec<Piece>,
    level: Compression,
}
impl<W: Write> Queue<W> {
    fn collect(&mut self) {
        let (piece, result) = self.jobs.take().expect("queued piece");
        let target = self.recipients.pop_front().expect("one sink per piece");
        target.lock().unwrap().accept(&piece, result);
        self.free.push(piece);
    }
    fn next(&mut self) -> Piece {
        self.free.pop().unwrap_or_else(|| Piece::new(self.level))
    }
}

/// One bounded queue across the outputs of a command. The locks only allow
/// ownership transfers. No pool job takes either lock.
// Equivalence: EQH-GZIP-OUTPUT
pub struct GzipQueue<W>(Arc<Mutex<Queue<W>>>);
impl<W> Clone for GzipQueue<W> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<W: Write> GzipQueue<W> {
    pub fn new(level: i32) -> io::Result<Self> {
        let level = match level {
            -1 => Compression::default(),
            0..=9 => Compression::new(level as u32),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid compression level",
                ))
            }
        };
        Ok(Self(Arc::new(Mutex::new(Queue {
            jobs: Ordered::new(),
            recipients: VecDeque::new(),
            free: Vec::new(),
            level,
        }))))
    }
    /// Bring all sinks up to the last full piece. Errors stay with their
    /// own stream and are reported on its next flush.
    pub fn drain(&self) {
        let mut q = self.0.lock().unwrap();
        while !q.jobs.is_empty() {
            q.collect();
        }
    }
    /// Begin a fresh member with the same ten-byte header as the continuous
    /// encoder (no optional fields, zero modification time and unknown OS).
    pub fn open(&self, mut file: W) -> io::Result<GzipPieces<W>> {
        let xfl = match self.0.lock().unwrap().level.level() {
            0 | 1 => 4,
            9 => 2,
            _ => 0,
        };
        file.write_all(&[31, 139, 8, 0, 0, 0, 0, 0, xfl, 255])?;
        Ok(GzipPieces {
            last: Ordered::new(),
            target: Arc::new(Mutex::new(Target {
                file,
                crc: Crc::new(),
                failure: None,
            })),
            queue: self.clone(),
            input: Vec::new(),
            history: 0,
            #[cfg(test)]
            submitted: 0,
        })
    }
}

/// Explicit close writes the only final block and trailer. Drop never does.
// Equivalence: EQH-GZIP-OUTPUT
pub struct GzipPieces<W> {
    target: Arc<Mutex<Target<W>>>,
    queue: GzipQueue<W>,
    input: Vec<u8>,
    history: usize,
    last: Ordered<io::Result<Piece>>,
    #[cfg(test)]
    submitted: usize,
}
impl<W: Write> GzipPieces<W> {
    fn submit(&mut self, preparing: bool) {
        #[cfg(test)]
        {
            self.submitted += 1;
        }
        let mut q = self.queue.0.lock().unwrap();
        if !preparing && q.jobs.is_full() {
            q.collect();
        }
        let mut piece = q.next();
        piece.input.clear();
        piece.input.reserve(SIZE + WINDOW);
        std::mem::swap(&mut self.input, &mut piece.input);
        self.input.clear();
        self.input
            .extend_from_slice(&piece.input[piece.input.len() - WINDOW..]);
        let history = std::mem::replace(&mut self.history, WINDOW);
        let job = move || {
            let result = piece.compress(history, false);
            (piece, result)
        };
        if preparing {
            self.last.submit(move || {
                let (piece, result) = job();
                result.map(|_| piece)
            });
        } else if parallelism::threads() == 1 {
            let (piece, result) = job();
            self.target.lock().unwrap().accept(&piece, result);
            q.free.push(piece);
        } else {
            q.recipients.push_back(self.target.clone());
            q.jobs.submit(job);
        }
    }
    fn tail(&mut self) -> impl FnOnce() -> io::Result<Piece> + Send + 'static {
        let mut piece = self.queue.0.lock().unwrap().next();
        piece.input = std::mem::take(&mut self.input);
        let history = self.history;
        move || {
            piece.compress(history, true)?;
            Ok(piece)
        }
    }

    fn limit(&self) -> usize {
        if self.history == 0 {
            2 * SIZE
        } else {
            SIZE + WINDOW
        }
    }

    fn append(&mut self, mut data: &[u8], preparing: bool) {
        while !data.is_empty() {
            // Keep short streams continuous. The first two pieces become
            // irrevocable together, regardless of the caller's buffer size.
            let limit = self.limit();
            let n = data.len().min(limit - self.input.len());
            self.input.extend_from_slice(&data[..n]);
            data = &data[n..];
            if self.input.len() == limit {
                if self.history == 0 {
                    let second = self.input.split_off(SIZE);
                    self.submit(preparing);
                    self.input.extend_from_slice(&second);
                }
                self.submit(preparing);
            }
        }
    }

    /// Schedule the outer buffer and suffix without touching any file. A
    /// buffer of at most SIZE can cross at most two full pieces (the initial
    /// pair). The caller bounds how many streams are prepared at once.
    pub fn prepare_close(&mut self, buffered: &[u8]) -> io::Result<()> {
        if !self.last.is_empty() || buffered.len() > SIZE {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.append(buffered, true);
        let job = self.tail();
        self.last.submit(job);
        Ok(())
    }

    /// Wait for the full pieces and report a failure among them. A caller
    /// whose message depends on it can tell a failed write from a failed close,
    /// whatever the number of threads.
    pub fn check(&self) -> io::Result<()> {
        self.queue.drain();
        self.target.lock().unwrap().check()
    }

    /// Give up an incomplete member. The pieces that are already full still
    /// go out, so that what is left does not depend on the number of threads.
    pub fn abort(self) {
        self.queue.drain();
    }

    pub fn close(mut self) -> io::Result<()> {
        self.flush()?;
        let piece = match self.last.take() {
            Some(result) => result?,
            None => self.tail()()?,
        };
        let mut target = self.target.lock().unwrap();
        target.emit(&piece)?;
        let mut trailer = [0; 8];
        trailer[..4].copy_from_slice(&target.crc.sum().to_le_bytes());
        trailer[4..].copy_from_slice(&target.crc.amount().to_le_bytes());
        target.file.write_all(&trailer)?;
        target.file.flush()
    }
}
impl<W: Write> Write for GzipPieces<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if !self.last.is_empty() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        // An earlier piece has failed. The caller need not go on.
        self.target.lock().unwrap().check()?;
        self.append(data, false);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.queue.drain();
        let mut target = self.target.lock().unwrap();
        // Keep full pieces in the buffered-write phase, even when prepared
        // alongside the final piece. Only close may emit the final piece.
        while self.last.len() > 1 {
            match self.last.take().unwrap() {
                Ok(piece) => target.accept(&piece, Ok(())),
                Err(e) => {
                    target.failure.get_or_insert(e);
                }
            }
        }
        target.check()?;
        target.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::util::CustomGzipOutputStream;
    use flate2::bufread::GzDecoder;
    use std::io::Read;

    fn encode(level: i32, data: &[u8], width: usize) -> Vec<u8> {
        let queue = GzipQueue::new(level).unwrap();
        let mut output = Vec::new();
        let mut pieces = queue.open(&mut output).unwrap();
        for chunk in data.chunks(width) {
            pieces.write_all(chunk).unwrap();
        }
        assert_eq!(
            pieces.submitted,
            if data.len() < 2 * SIZE {
                0
            } else {
                data.len() / SIZE
            }
        );
        pieces.close().unwrap();
        drop(queue);
        output
    }

    #[test]
    fn one_member_independent_of_write_boundaries() {
        let data: Vec<_> = (0..SIZE * 2 + 1).map(|i| (i % 29177) as u8).collect();
        for (level, len) in [
            (0, SIZE - 1),
            (1, SIZE),
            (1, data.len()),
            (5, SIZE + 1),
            (9, data.len()),
            (5, 0),
            (5, 1),
        ] {
            let data = &data[..len];
            let encoded = encode(level, data, 971);
            assert_eq!(encoded, encode(level, data, SIZE * 3));
            let mut decoder = GzDecoder::new(encoded.as_slice());
            let mut decoded = Vec::new();
            decoder.read_to_end(&mut decoded).unwrap();
            assert_eq!(decoded, data);
            assert!(decoder.into_inner().is_empty());
        }
    }

    #[test]
    fn continuous_streams_and_prepared_tails() {
        let data = vec![17; 2 * SIZE - 1];
        for level in 0..=9 {
            let mut expected = Vec::new();
            let mut stream = CustomGzipOutputStream::new(&mut expected, level).unwrap();
            stream.write(&data).unwrap();
            stream.close().unwrap();
            drop(stream);
            let mut output = Vec::new();
            let q = GzipQueue::new(level).unwrap();
            let mut writer = q.open(&mut output).unwrap();
            writer.write_all(&data).unwrap();
            writer.prepare_close(&[]).unwrap();
            writer.close().unwrap();
            drop(q);
            // A one-shot finish can choose different blocks than a
            // streaming encoder at levels 0 and 1. Check the envelope
            // and all decoded bytes there as well.
            assert_eq!(output, encode(level, &data, 313));
            assert_eq!(expected[..10], output[..10]);
            assert_eq!(expected[expected.len() - 8..], output[output.len() - 8..]);
            let mut decoder = GzDecoder::new(output.as_slice());
            let mut decoded = Vec::new();
            decoder.read_to_end(&mut decoded).unwrap();
            assert_eq!(decoded, data);
            assert!(decoder.into_inner().is_empty());
            if level >= 2 {
                assert!(expected == output, "level {level}");
            }
        }
    }

    #[test]
    fn combined_crc_and_length_cross_four_gib() {
        // A full 2^32 zero bytes followed by three nonzero bytes. The
        // expected CRC is from streaming the same blocks through zlib.
        let mut block = Crc::new();
        block.update(&vec![0; SIZE]);
        let mut total = Crc::new();
        for _ in 0..(1_u64 << 32) / SIZE as u64 {
            total.combine(&block);
        }
        let mut tail = Crc::new();
        tail.update(b"abc");
        total.combine(&tail);
        assert_eq!(total.amount(), 3);
        assert_eq!(total.sum(), 0xeb2147cc);
    }

    #[test]
    fn queued_failure_stays_with_its_file() {
        let mut bad = [0; 23];
        let mut good = Vec::new();
        let queue = GzipQueue::<Box<dyn Write>>::new(5).unwrap();
        // Enough space for the header and part of the first block.
        let mut a = queue.open(Box::new(bad.as_mut_slice())).unwrap();
        let mut b = queue.open(Box::new(&mut good)).unwrap();
        let input = vec![42; SIZE * 2];
        a.write_all(&input).unwrap();
        b.write_all(b"same queue").unwrap();
        queue.drain();
        b.prepare_close(&[]).unwrap();
        b.close().unwrap();
        assert_eq!(a.close().unwrap_err().kind(), io::ErrorKind::WriteZero);
        drop(queue);
        assert_eq!(bad, encode(5, &input, SIZE)[..23]);
        assert_eq!(good, encode(5, b"same queue", 1));
    }

    #[test]
    fn the_first_failure_counts_and_ends_the_file() {
        let mut piece = Piece::new(Compression::new(5));
        piece.input = b"text".to_vec();
        piece.compress(0, false).unwrap();
        let mut target = Target {
            file: Vec::new(),
            crc: Crc::new(),
            failure: None,
        };
        target.accept(&piece, Ok(()));
        target.accept(&piece, Err(io::ErrorKind::OutOfMemory.into()));
        target.accept(&piece, Err(io::ErrorKind::BrokenPipe.into()));
        target.accept(&piece, Ok(()));
        assert_eq!(
            target.check().unwrap_err().kind(),
            io::ErrorKind::OutOfMemory
        );
        assert_eq!(target.file, piece.output);
    }

    #[test]
    fn a_piece_refers_to_the_text_before_it() {
        // Without the dictionary each piece would hold the random part again.
        let mut state = 1_u32;
        let part: Vec<_> = (0..20_000)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 16) as u8
            })
            .collect();
        let data: Vec<_> = part.iter().copied().cycle().take(4 * SIZE).collect();
        let size = encode(5, &data, SIZE).len();
        assert!(size < 50_000, "{size}");
    }

    #[test]
    fn streams_that_alternate_on_one_queue_keep_their_pieces() {
        let data: Vec<Vec<u8>> = (0..3_usize)
            .map(|k| (0..SIZE * 5).map(|i| (i % (7919 + k)) as u8).collect())
            .collect();
        let mut files = vec![Vec::new(); data.len()];
        let queue = GzipQueue::new(1).unwrap();
        let mut streams: Vec<_> = files.iter_mut().map(|f| queue.open(f).unwrap()).collect();
        for at in (0..SIZE * 5).step_by(SIZE / 2) {
            for (stream, data) in streams.iter_mut().zip(&data) {
                stream.write_all(&data[at..at + SIZE / 2]).unwrap();
            }
        }
        for mut stream in streams.drain(..) {
            stream.prepare_close(&[]).unwrap();
            stream.close().unwrap();
        }
        drop((streams, queue));
        for (file, data) in files.iter().zip(&data) {
            assert!(*file == encode(1, data, SIZE));
        }
    }

    #[test]
    fn prepared_full_pieces_wait_for_flush() {
        let mut bad = [0; 23];
        let mut good = Vec::new();
        let queue = GzipQueue::<Box<dyn Write>>::new(5).unwrap();
        let mut a = queue.open(Box::new(bad.as_mut_slice())).unwrap();
        let mut b = queue.open(Box::new(&mut good)).unwrap();
        let input = vec![42; SIZE * 2];
        a.write_all(&input[..SIZE + 1]).unwrap();
        b.write_all(b"same ").unwrap();
        queue.drain();
        a.prepare_close(&input[SIZE + 1..]).unwrap();
        b.prepare_close(b"queue").unwrap();
        // Preparing both pieces must not emit either one.
        assert!(a.target.lock().unwrap().failure.is_none());
        assert_eq!(a.flush().unwrap_err().kind(), io::ErrorKind::WriteZero);
        b.close().unwrap();
        assert_eq!(a.close().unwrap_err().kind(), io::ErrorKind::WriteZero);
        drop(queue);
        assert_eq!(bad, encode(5, &input, SIZE)[..23]);
        assert_eq!(good, encode(5, b"same queue", 1));
    }

    #[test]
    fn an_abandoned_member_keeps_all_full_pieces() {
        let data: Vec<_> = (0..SIZE * 5 + 9).map(|i| (i % 29177) as u8).collect();
        let whole = encode(5, &data, SIZE);
        let last = {
            let mut piece = Piece::new(Compression::new(5));
            piece.input = data[SIZE * 5 - WINDOW..].to_vec();
            piece.compress(WINDOW, true).unwrap();
            piece.output.len()
        };
        let mut left = Vec::new();
        let queue = GzipQueue::new(5).unwrap();
        let mut pieces = queue.open(&mut left).unwrap();
        pieces.write_all(&data).unwrap();
        pieces.abort();
        drop(queue);
        assert!(left == whole[..whole.len() - 8 - last]);
    }

    #[test]
    fn a_failed_piece_is_reported_before_the_end() {
        let mut bad = [0; 23];
        let queue = GzipQueue::new(5).unwrap();
        let mut pieces = queue.open(bad.as_mut_slice()).unwrap();
        pieces.write_all(&vec![42; SIZE]).unwrap();
        pieces.check().unwrap();
        pieces.write_all(&vec![42; SIZE]).unwrap();
        assert_eq!(pieces.check().unwrap_err().kind(), io::ErrorKind::WriteZero);
        let submitted = pieces.submitted;
        assert_eq!(
            pieces.write(&vec![42; SIZE]).unwrap_err().kind(),
            io::ErrorKind::WriteZero
        );
        assert_eq!(pieces.submitted, submitted);
        assert_eq!(pieces.close().unwrap_err().kind(), io::ErrorKind::WriteZero);
    }

    #[test]
    fn short_write_then_failure_leaves_a_prefix() {
        struct FailOnce(Vec<u8>, bool);
        impl Write for FailOnce {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if !self.1 && self.0.len() >= 27 {
                    self.1 = true;
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                let n = bytes.len().min(17);
                self.0.extend_from_slice(&bytes[..n]);
                Ok(n)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let data = vec![11; 3 * SIZE];
        let mut sink = FailOnce(Vec::new(), false);
        let queue = GzipQueue::new(5).unwrap();
        let mut pieces = queue.open(&mut sink).unwrap();
        pieces.write_all(&data).unwrap();
        assert_eq!(
            pieces.close().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        drop(queue);
        assert!(sink.1);
        assert_eq!(sink.0, encode(5, &data, SIZE)[..27]);
    }
}
