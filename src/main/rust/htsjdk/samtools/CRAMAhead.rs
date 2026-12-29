//! Decode bounded, single-slice CRAM frames on the ordered pool. The stream
//! remains authoritative, including its errors, header checks and warnings.
//! A job has no reference source. Only the iterator can fetch a region.
// See EQH-CRAM-AHEAD

#[path = "CRAMPackedSlice.rs"]
mod packed;
use super::{
    cram::{
        build::CRAMReferenceRegion,
        common::CRAMVersion,
        compression::{
            fqzcomp::FQZCompDecode,
            nametokenisation::NameTokenisationDecode,
            range::RangeDecode,
            rans::{RANS4x8Decode, RANSNx16Decode},
            BZIP2ExternalCompressor, LZMAExternalCompressor,
        },
        io::{ITF8, LTF8},
        r#ref::ReferenceBases,
        structure::{
            block::{Block, BlockCompressionMethod as Method},
            AlignmentContext, CompressorCache, ContainerHeader, Slice, SliceBlocks,
            SliceBlocksReadStreams,
        },
    },
    util::{
        heap_limit,
        parallelism::{in_job, threads, Ordered},
        GzipCodec,
    },
};
use md5::Digest;
pub(crate) use packed::{Plan, Ready};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io::{self, BufReader, Read},
    ops::Range,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

const MIB: usize = 1024 * 1024;
const MAX_FRAME: usize = 2 * MIB;
const MAX_BLOCKS: usize = 4 * MIB;
const MAX_RECORDS: i32 = 10_000;
// Reserve the worst-case working set, including codec scratch, before
// reading the full frame. See EQH-CRAM-AHEAD for the component limits.
const JOB_BYTES: usize = 32 * MIB;
const BUDGET: usize = 4 * JOB_BYTES;
const WINDOW: usize = 64 * 1024;
static USED: AtomicUsize = AtomicUsize::new(0);

/// The job and the reader share this charge until both release their bytes.
/// Readers that find the budget full make progress without the pool.
pub(crate) struct Charge(&'static AtomicUsize);
impl Charge {
    fn next(used: usize) -> Option<usize> {
        (used <= BUDGET - JOB_BYTES).then_some(used + JOB_BYTES)
    }
    fn acquire(used: &'static AtomicUsize) -> Option<Self> {
        used.try_update(Ordering::Relaxed, Ordering::Relaxed, Self::next)
            .ok()
            .map(|_| Self(used))
    }
}
impl Drop for Charge {
    fn drop(&mut self) {
        self.0.fetch_sub(JOB_BYTES, Ordering::Relaxed);
    }
}

/// What the header of a container says that the reader has not reached yet
struct Preview {
    offset: u64,
    prefix: [u8; 64],
    len: usize,
    suitable: bool,
    /// It holds one slice, which then has the same alignment.
    single: bool,
    alignment: AlignmentContext,
    digest: Option<SliceDigest>,
}

struct Frame {
    bytes: Vec<u8>,
    charge: Arc<Charge>,
}

/// Check the prediction even for a file that changes between the positional
/// read and the ordinary buffered read. Never change the latter's requests.
struct Input {
    file: BufReader<File>,
    expected: Option<Arc<Frame>>,
    matched: usize,
}
struct Reader(Rc<RefCell<Input>>);
impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut input = self.0.borrow_mut();
        let n = input.file.read(buf)?;
        if let Some(frame) = &input.expected {
            let end = input.matched + n;
            if frame.bytes.get(input.matched..end) == Some(&buf[..n]) {
                input.matched = end;
            } else {
                input.expected = None;
            }
        }
        Ok(n)
    }
}

// Equivalence: EQH-CRAM-AHEAD
pub(super) struct Ahead {
    input: Rc<RefCell<Input>>,
    version: CRAMVersion,
    /// The place behind the last known container
    next: Option<u64>,
    /// The next containers, as far as their headers are known
    known: VecDeque<Preview>,
    /// The first of them, `None` for one that is left to the reader
    frames: VecDeque<Option<Arc<Frame>>>,
    jobs: Ordered<Option<Decoded>>,
    /// The digest of the container that the reader has now
    digest: Option<SliceDigest>,
    fragment: Option<Arc<Fragment>>,
    /// The bases just before the fragment
    lead: Arc<Vec<u8>>,
    /// The charges of all readers
    used: &'static AtomicUsize,
    /// The size of the largest frame that a job may have
    most: usize,
    /// The least number of bases that is worth a digest on the pool
    least: usize,
    /// The longest lead of a fragment
    window: usize,
    /// The largest array that a charge covers
    room: usize,
    #[cfg(test)]
    eager: bool,
    #[cfg(test)]
    taken: Rc<std::cell::Cell<usize>>,
}

impl Ahead {
    pub(super) fn enabled(file: &File) -> bool {
        cfg!(unix) && threads() > 1 && !in_job() && file.metadata().is_ok_and(|m| m.is_file())
    }
    pub(super) fn new(file: File) -> (impl Read, Self) {
        let input = Rc::new(RefCell::new(Input {
            file: BufReader::new(file),
            expected: None,
            matched: 0,
        }));
        (
            Reader(input.clone()),
            Self {
                input,
                version: CRAMVersion::new(3, 0),
                next: None,
                known: VecDeque::new(),
                frames: VecDeque::new(),
                jobs: Ordered::new(),
                digest: None,
                fragment: None,
                lead: Arc::default(),
                used: &USED,
                most: MAX_FRAME,
                least: MIB,
                window: WINDOW,
                room: JOB_BYTES - MIB,
                #[cfg(test)]
                eager: false,
                #[cfg(test)]
                taken: Rc::default(),
            },
        )
    }
    pub(super) fn start(&mut self, first: i64, version: CRAMVersion) {
        if version.getMajor() == 3 {
            self.version = version;
            self.next = Some(first as u64);
        }
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(super) fn fill(&mut self) {
        if in_job() {
            self.stop();
            return;
        }
        while self.frames.len() < threads().min(BUDGET / JOB_BYTES) {
            // Leave room for one fragment when a large slice is approaching.
            let lent = self.fragment.as_ref().is_some_and(|f| f.charge.is_none());
            if self.jobs.len() == BUDGET / JOB_BYTES - 1
                && !lent
                && self.frames.front().is_some_and(Option::is_some)
                && self.known[0].alignment.getAlignmentSpan() >= self.least as i32
            {
                break;
            }
            let index = self.frames.len();
            if self.known.len() == index && !self.look() {
                break;
            }
            let head = &self.known[index];
            let mut frame = None;
            if head.suitable {
                if let Some(charge) = Charge::acquire(self.used) {
                    let Some(bytes) = self.read(head) else {
                        self.next = None;
                        self.known.truncate(index);
                        break;
                    };
                    let charge = Arc::new(charge);
                    frame = Some(Arc::new(Frame { bytes, charge }));
                } else if index > 0 {
                    // Other readers have the whole budget now. The reader does not
                    // need this container yet, so there can be room for it later.
                    break;
                }
            }
            // A reader that closes before a job starts gives up the
            // frame and its charge even if all workers are reserved.
            let pending = frame.as_ref().map(Arc::downgrade);
            self.frames.push_back(frame);
            let Some(pending) = pending else {
                continue;
            };
            let version = self.version;
            self.jobs.submit(move || {
                debug_assert!(in_job());
                let frame = pending.upgrade()?;
                decode(&frame.bytes, version, frame.charge.clone())
            });
            #[cfg(test)]
            if self.eager {
                self.jobs.visit(|_| {});
            }
        }
        let mut input = self.input.borrow_mut();
        input.expected = self.frames.front().cloned().flatten();
        input.matched = 0;
    }

    // Equivalence: EQH-CRAM-AHEAD
    /// Look at the header of one more container. False if none can be predicted.
    fn look(&mut self) -> bool {
        let Some(head) = self.next.and_then(|offset| self.peek(offset)) else {
            self.next = None;
            return false;
        };
        self.next = Some(head.offset + head.len as u64);
        self.known.push_back(head);
        true
    }

    /// Neither the container length nor the header CRC is trusted by HTSJDK.
    /// They bound predictions only. A mismatch abandons all later guesses.
    #[cfg(unix)]
    fn peek(&self, offset: u64) -> Option<Preview> {
        use std::os::unix::fs::FileExt;
        let input = self.input.borrow();
        let mut prefix = [0; 64];
        let file = input.file.get_ref();
        file.read_exact_at(&mut prefix, offset).ok()?;
        let mut rest = prefix.as_slice();
        let header = ContainerHeader::fromInputStream(&self.version, &mut rest).ok()?;
        let start = prefix.len() - rest.len();
        if header.isEOF() || crc32fast::hash(&prefix[..start - 4]) != header.getChecksum() as u32 {
            return None;
        }
        let len = start + usize::try_from(header.getContainerBlocksByteSize()).ok()?;
        let single = header.getLandmarks().len() == 1;
        let suitable = single
            && (1..=MAX_RECORDS).contains(&header.getNumberOfRecords())
            && (64..=self.most).contains(&len);
        Some(Preview {
            offset,
            prefix,
            len,
            suitable,
            single,
            alignment: *header.getAlignmentContext(),
            digest: None,
        })
    }
    #[cfg(unix)]
    fn read(&self, head: &Preview) -> Option<Vec<u8>> {
        use std::os::unix::fs::FileExt;
        let mut bytes = vec![0; head.len];
        bytes[..64].copy_from_slice(&head.prefix);
        let input = self.input.borrow();
        let file = input.file.get_ref();
        file.read_exact_at(&mut bytes[64..], head.offset + 64)
            .ok()?;
        Some(bytes)
    }
    #[cfg(not(unix))]
    fn peek(&self, _: u64) -> Option<Preview> {
        None
    }
    #[cfg(not(unix))]
    fn read(&self, _: &Preview) -> Option<Vec<u8>> {
        None
    }

    fn stop(&mut self) {
        self.jobs = Ordered::new();
        self.forget_digests();
        self.known.clear();
        self.frames.clear();
        self.next = None;
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(super) fn take(&mut self) -> Option<Decoded> {
        // The digest of the container before goes, whether the reader has asked for it or not.
        self.digest = self.known.pop_front().and_then(|head| head.digest);
        // A container without a job says nothing about the next one.
        let frame = self.frames.pop_front()??;
        let mut input = self.input.borrow_mut();
        let matched = input.expected.take().is_some() && input.matched == frame.bytes.len();
        drop(input);
        if !matched || in_job() {
            self.stop();
            return None;
        }
        let decoded = self.jobs.take().flatten();
        #[cfg(test)]
        if matches!(
            &decoded,
            Some(Decoded {
                payload: Payload::Records(_),
                ..
            })
        ) {
            self.taken.set(self.taken.get() + 1);
        }
        decoded
    }
}

/// The array of the bases that the reader has got for one slice, either only these or the whole
/// contig. Digests of later slices use it too, and share its charge.
struct Fragment {
    #[cfg(test)]
    _alive: tests::Alive,
    /// None for a contig that the region has too. The digests end when the region gets others.
    charge: Option<Charge>,
    index: i32,
    /// From 0 on
    start: i32,
    bases: Arc<Vec<u8>>,
}

/// The bases of one digest: the end of a lead, then a part of the fragment behind it
struct Hashed {
    lead: Arc<Vec<u8>>,
    skip: usize,
    fragment: Arc<Fragment>,
    range: Range<usize>,
}

// Equivalence: EQH-CRAM-AHEAD
/// A digest that a job computes for a later slice. Only the reader owns the bases. The job
/// looks for them before each piece, so it ends soon after the digest has been dropped.
pub(crate) struct SliceDigest {
    bases: Arc<Hashed>,
    job: Ordered<Option<md5::Md5>>,
}

impl SliceDigest {
    const PIECE: usize = MIB;

    fn submit(bases: Hashed) -> Self {
        let bases = Arc::new(bases);
        let (wanted, range) = (Arc::downgrade(&bases), bases.range.clone());
        let mut job = Ordered::for_long_work_ahead();
        #[cfg(test)]
        tests::BEGUN.set(tests::BEGUN.get() + 1);
        job.submit(move || {
            let mut state = md5::Md5::new();
            let bases = wanted.upgrade()?;
            state.update(&bases.lead[bases.skip..]);
            drop(bases);
            for start in range.clone().step_by(Self::PIECE) {
                let end = range.end.min(start + Self::PIECE);
                state.update(&wanted.upgrade()?.fragment.bases[start..end]);
                #[cfg(test)]
                tests::PIECES.fetch_add((range.len() == tests::LONG) as usize, Ordering::SeqCst);
            }
            Some(state)
        });
        Self { bases, job }
    }

    // Equivalence: EQH-CRAM-AHEAD
    /// The digest of `actual`, if the job has hashed its beginning. The header of a container
    /// only predicts the bases, so all of them are compared, except with themselves.
    pub(crate) fn finish(mut self, actual: &[u8]) -> Option<[u8; 16]> {
        let bases = &self.bases;
        let rest = actual.strip_prefix(&bases.lead[bases.skip..])?;
        let hashed = &bases.fragment.bases[bases.range.clone()];
        let (same, tail) = rest.split_at_checked(hashed.len())?;
        if !std::ptr::eq(same, hashed) && same != hashed {
            return None;
        }
        let mut state = self.job.take()??;
        state.update(tail);
        #[cfg(test)]
        {
            tests::DIGESTS.set(tests::DIGESTS.get() + 1);
            if bases.skip < bases.lead.len() {
                tests::LEADS.set(tests::LEADS.get() + 1);
            }
        }
        Some(state.finalize().into())
    }
}

/// How many bases of a span are there without a gap, from its first one on, in a piece of the
/// sequence that begins at `start`
fn overlap(span: &Range<i32>, start: i32, length: usize) -> usize {
    if start < 0 || start > span.start {
        return 0;
    }
    let end = (start as usize + length).min(span.end as usize);
    end.saturating_sub(span.start as usize)
}

/// The place in the sequence, from 0 on, of the first base in the array behind these bases
fn first(region: &CRAMReferenceRegion<'_>, bases: &ReferenceBases) -> i32 {
    region.getRegionStart() - bases.offset() as i32
}

impl Preview {
    /// The reference and the span of the only slice, from 0 on
    fn span(&self) -> Option<(i32, Range<i32>)> {
        let reference = self.alignment.getReferenceContext();
        let start = self.alignment.getAlignmentStart().checked_sub(1)?;
        let end = start.checked_add(self.alignment.getAlignmentSpan())?;
        (self.single && reference.isMappedSingleRef() && start >= 0)
            .then(|| (reference.getReferenceContextID(), start..end))
    }
    /// Whether the region will probably still have the same contig after this container
    fn stays_on(&self, index: i32) -> bool {
        let reference = self.alignment.getReferenceContext();
        reference.isUnmappedUnplaced()
            || reference.isMappedSingleRef() && reference.getReferenceContextID() == index
    }
}

impl Ahead {
    // Equivalence: EQH-CRAM-AHEAD
    pub(super) fn take_digest(&mut self) -> Option<SliceDigest> {
        if in_job() {
            self.stop();
        }
        self.digest.take()
    }

    /// The jobs of all digests end soon, and nothing here holds the bases any more.
    pub(super) fn forget_digests(&mut self) {
        self.digest = None;
        for head in &mut self.known {
            head.digest = None;
        }
        self.fragment = None;
        self.lead = Arc::default();
    }

    // Equivalence: EQH-CRAM-VIEW
    /// The region has got these bases. If they are not of the same contig as before, the old one
    /// has to go, unless a charge covers it.
    pub(super) fn region_has(&mut self, bases: Option<&ReferenceBases>) {
        let goes = |fragment: &Arc<Fragment>| {
            fragment.charge.is_none()
                && bases.is_none_or(|bases| !Arc::ptr_eq(bases.array(), &fragment.bases))
        };
        let of_digest = |digest: &mut SliceDigest| goes(&digest.bases.fragment);
        self.digest.take_if(of_digest);
        for head in &mut self.known {
            head.digest.take_if(of_digest);
        }
        self.fragment.take_if(|fragment| goes(fragment));
    }

    // Equivalence: EQH-CRAM-AHEAD
    /// Slices of a file in name order often span almost the same large interval. While the
    /// reader uses this slice, hash the bases of the next ones on the pool, one job for each,
    /// the nearest slice first. The bases are those that the reader has already got. No job
    /// can ask for reference data.
    pub(super) fn predict_digests(&mut self, region: &CRAMReferenceRegion<'_>) {
        if in_job() {
            self.stop();
            return;
        }
        self.extend_lead(region);
        debug_assert!(self.lead.len() <= self.window);
        let large = region.snapshot().is_some_and(|b| b.len() >= self.least);
        let mut stays = true;
        for index in 0..digests_ahead() {
            // Look for headers that no other job needs yet only behind a large slice.
            if index == self.known.len() && !(large && self.look()) {
                break;
            }
            stays &= self.known[index].stays_on(region.getReferenceIndex());
            if self.known[index].digest.is_none() {
                let bases = self.bases_for(index, region, stays);
                self.known[index].digest = bases.map(SliceDigest::submit);
            }
        }
        if self.known.iter().all(|head| head.digest.is_none()) {
            self.fragment = None;
        }
    }

    /// The present slice may begin a little before the fragment. Save the bases between them.
    fn extend_lead(&mut self, region: &CRAMReferenceRegion<'_>) {
        let (Some(fragment), Some(bases)) = (&self.fragment, region.snapshot()) else {
            return;
        };
        let before = i64::from(fragment.start) - i64::from(region.getRegionStart());
        let lead = usize::try_from(before)
            .ok()
            .filter(|length| (self.lead.len() + 1..=self.window).contains(length))
            .and_then(|length| bases.get(..length));
        if let (true, Some(lead)) = (region.getReferenceIndex() == fragment.index, lead) {
            self.lead = Arc::new(lead.to_vec());
        }
    }

    // Equivalence: EQH-CRAM-AHEAD
    /// The bases that a job can hash for a known container. The reader hashes those behind them.
    /// `stays` tells whether the region will have the same contig until then.
    fn bases_for(
        &mut self,
        index: usize,
        region: &CRAMReferenceRegion<'_>,
        stays: bool,
    ) -> Option<Hashed> {
        let (reference, span) = self.known[index].span()?;
        if span.len() < self.least {
            return None;
        }
        let suits = |f: &Fragment| f.index == reference && (stays || f.charge.is_some());
        let fragment = self.fragment.as_ref();
        let kept = fragment.filter(|f| suits(f)).map_or(0, |f| {
            let lead = self.lead.len();
            overlap(&span, f.start - lead as i32, lead + f.bases.len())
        });
        let present = region.snapshot();
        let present = present.filter(|_| region.getReferenceIndex() == reference);
        let present = present.map_or(0, |b| overlap(&span, first(region, b), b.array().len()));
        if present >= self.least && present > kept + self.window {
            self.replace_fragment(region, stays);
        } else if kept < self.least {
            return None;
        }
        // The present bases can have been refused.
        let fragment = self.fragment.clone().filter(|f| suits(f))?;
        let lead = self.lead.clone();
        let skip = span.start - (fragment.start - lead.len() as i32);
        let skip = usize::try_from(skip).ok()?.min(lead.len());
        let start = (span.start - fragment.start).max(0) as usize;
        let end = usize::try_from(span.end - fragment.start).ok()?;
        let range = start..end.min(fragment.bases.len());
        (range.len() >= self.least).then_some(Hashed {
            lead,
            skip,
            fragment,
            range,
        })
    }

    // Equivalence: EQH-CRAM-AHEAD, EQH-CRAM-VIEW
    /// Take the present bases as the fragment. The old one stays if there is no charge. A contig
    /// needs none as long as the region has it.
    fn replace_fragment(&mut self, region: &CRAMReferenceRegion<'_>, stays: bool) {
        let Some(bases) = region.snapshot() else {
            return;
        };
        let mut charge = None;
        if !(stays && bases.is_lent()) {
            if bases.array().capacity() > self.room {
                return;
            }
            // Without a digest in need of it, the old one gives its charge to the new one.
            self.fragment.take_if(|f| Arc::strong_count(f) == 1);
            charge = Charge::acquire(self.used);
            if charge.is_none() {
                return;
            }
        }
        self.lead = Arc::default();
        self.fragment = Some(Arc::new(Fragment {
            #[cfg(test)]
            _alive: tests::Alive::new([&tests::LENT, &tests::FRAGMENTS][charge.is_some() as usize]),
            charge,
            index: region.getReferenceIndex(),
            start: first(region, bases),
            bases: Arc::clone(bases.array()),
        }));
    }
}

/// How many slices behind the present one can have a digest ahead. While the reader waits for
/// one, it computes another itself, and only then submits new ones. In this time each thread
/// of the pool ends the one that it has begun and needs one more.
fn digests_ahead() -> usize {
    match threads() {
        1 => 0,
        n => 2 * (n - 1) + 1,
    }
}

type Changes = Vec<(usize, Vec<u8>)>;

pub(crate) enum Payload {
    Blocks(SliceBlocksReadStreams),
    Records(packed::PackedSlice),
}

pub(crate) struct Decoded {
    payload: Payload,
    charge: Arc<Charge>,
    four: Changes,
    rans: Changes,
    names: Changes,
}

impl Decoded {
    /// At the original point of use, account for every array in order. A heap
    /// failure must leave exactly the earlier blocks in the decoder cache.
    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn accept(
        self,
        slice: &Slice,
        cache: &mut CompressorCache,
    ) -> io::Result<(Payload, Arc<Charge>)> {
        let mut reserved = heap_limit::Reserved::default();
        let blocks = slice.getSliceBlocks();
        let ordered = || {
            std::iter::once(blocks.getCoreBlock()).chain(
                blocks
                    .getExternalContentIDs()
                    .into_iter()
                    .filter_map(|id| blocks.getExternalBlock(id)),
            )
        };
        for (index, block) in ordered().enumerate() {
            let size = block.getUncompressedContentSize() as usize;
            heap_limit::make_room(size);
            if let Err(error) = reserved.add(size) {
                // Rebuild the partial lookup state without any reference access.
                for block in ordered().take(index + 1) {
                    if matches!(
                        block.getCompressionMethod(),
                        Method::RANS | Method::RANSNx16 | Method::NAME_TOKENISER
                    ) {
                        let _ = block.getUncompressedContent(cache);
                    }
                }
                return Err(error);
            }
        }
        for (method, changes) in [
            (Method::RANS, self.four),
            (Method::RANSNx16, self.rans),
            (Method::NAME_TOKENISER, self.names),
        ] {
            if !changes.is_empty() {
                cache.apply_lookup(method, Some(&changes));
            }
        }
        let mut payload = self.payload;
        if let Payload::Blocks(streams) = &mut payload {
            streams.reserved = reserved;
        }
        Ok((payload, self.charge))
    }
}

/// Whether a job may decode this block
fn suits(block: &Block) -> bool {
    let size = block.getUncompressedContentSize() as usize;
    let data = block.getCompressedContent();
    if block.getCompressionMethod() == Method::NAME_TOKENISER {
        return data.len() >= 9
            && size <= MIB / 2
            && u32::from_le_bytes(data[..4].try_into().unwrap()) as usize == size
            && u32::from_le_bytes(data[4..8].try_into().unwrap()) <= MAX_RECORDS as u32;
    }
    size <= 2 * MIB
}

// Decoder tables can be larger than the whole compressed frame. Keep
// two spare sets across jobs, including jobs helped by different readers.
// A set has a single owner throughout a decode. No lock covers codec work.
#[derive(Default)]
struct Decoders {
    four: Option<RANS4x8Decode>,
    rans: Option<RANSNx16Decode>,
    names: Option<NameTokenisationDecode>,
}

static SPARES: std::sync::Mutex<Vec<Decoders>> = std::sync::Mutex::new(Vec::new());

impl Decoders {
    // Equivalence: EQH-CRAM-AHEAD
    fn take() -> Self {
        let mut set = SPARES.lock().unwrap().pop().unwrap_or_default();
        // Discard every prefix length before reading any bytes, including
        // when a previous frame failed in the middle of a table.
        if let Some(d) = &mut set.four {
            d.tables.start_slice();
        }
        if let Some(d) = &mut set.rans {
            d.tables.start_slice();
        }
        if let Some(d) = &mut set.names {
            d.rans.tables.start_slice();
        }
        set
    }
    fn recycle(self) {
        let mut spares = SPARES.lock().unwrap();
        if spares.len() < 2 {
            spares.push(self);
        }
    }
}

/// The iterator handles metadata diagnostics, including slice tags. Use the same
/// block count as Slice::fromInputStream, never the container's block count.
// Equivalence: EQH-CRAM-AHEAD
fn decode(mut input: &[u8], version: CRAMVersion, charge: Arc<Charge>) -> Option<Decoded> {
    ContainerHeader::fromInputStream(&version, &mut input).ok()?;
    let mut compression = input;
    let metadata = Block::read(&version, &mut input).ok()?;
    let header = Block::read(&version, &mut input).ok()?;
    let mut data = header.getRawContent().ok()?;
    let id = ITF8::readUnsignedITF8(&mut data).ok()?;
    let start = ITF8::readUnsignedITF8(&mut data).ok()?;
    let _span = ITF8::readUnsignedITF8(&mut data).ok()?;
    let records = ITF8::readUnsignedITF8(&mut data).ok()?;
    let counter = LTF8::readUnsignedLTF8(&mut data).ok()?;
    let count = ITF8::readUnsignedITF8(&mut data).ok()?;
    if !(2..=256).contains(&count) {
        return None;
    }
    let blocks = SliceBlocks::fromInputStream(&version, count, &mut input).ok()?;
    if !input.is_empty() {
        return None;
    }
    // Decode nothing that the reader would have to decode again.
    let mut left = MAX_BLOCKS;
    let ids = blocks.getExternalContentIDs();
    let external = ids.into_iter().filter_map(|id| blocks.getExternalBlock(id));
    for block in std::iter::once(blocks.getCoreBlock()).chain(external) {
        left = left.checked_sub(block.getUncompressedContentSize() as usize)?;
        if !suits(block) {
            return None;
        }
    }
    let mut decoders = Decoders::take();
    let mut gzip = GzipCodec::new();
    let mut streams = SliceBlocksReadStreams::from_blocks(&blocks, |block: &Block| {
        let size = block.getUncompressedContentSize() as usize;
        let unsupported = io::ErrorKind::Unsupported;
        let data = block.getCompressedContent();
        let bytes = match block.getCompressionMethod() {
            Method::ADAPTIVE_ARITHMETIC => RangeDecode::predict(data)?,
            Method::BZIP2 => BZIP2ExternalCompressor::predict(data, size)?,
            Method::LZMA => LZMAExternalCompressor::predict(data, size)?,
            Method::FQZCOMP => FQZCompDecode::predict(data, size)?,
            Method::RAW => data.to_vec(),
            Method::GZIP => gzip.complete_member(data, size)?,
            Method::RANS => decoders
                .four
                .get_or_insert_with(|| {
                    let mut decoder = RANS4x8Decode::new();
                    decoder.tables.start_slice();
                    decoder
                })
                .uncompress(data)?,
            Method::RANSNx16 => decoders
                .rans
                .get_or_insert_with(|| {
                    let mut decoder = RANSNx16Decode::new();
                    decoder.tables.start_slice();
                    decoder
                })
                .uncompress(data)?,
            Method::NAME_TOKENISER => decoders
                .names
                .get_or_insert_with(|| {
                    let mut decoder = NameTokenisationDecode::new();
                    decoder.rans.tables.start_slice();
                    decoder
                })
                .uncompress(data, 0)?,
        };
        if bytes.len() != size {
            return Err(unsupported.into());
        }
        Ok(bytes)
    })
    .ok()?;
    let four = decoders
        .four
        .as_ref()
        .map(|d| d.tables.changes())
        .unwrap_or_default();
    let rans = decoders
        .rans
        .as_ref()
        .map(|d| d.tables.changes())
        .unwrap_or_default();
    let names = decoders
        .names
        .as_ref()
        .map(|d| d.rans.tables.changes())
        .unwrap_or_default();
    decoders.recycle();
    let mut warned = false;
    let header = (metadata.getCompressedContentSize() <= 4096)
        .then(|| {
            super::cram::structure::CompressionHeader::fromInputStreamWithWarning(
                &version,
                &mut compression,
                |_| warned = true,
            )
            .ok()
        })
        .flatten();
    let plan = header.as_ref().filter(|_| !warned).and_then(|header| {
        Plan::new(
            header,
            super::cram::r#ref::ReferenceContext::new(id).ok()?,
            start,
            records,
            counter,
        )
    });
    let payload = match plan {
        Some(plan) => match plan.read(&mut streams) {
            Some(batch) => Payload::Records(batch),
            None => {
                // The abandoned plan only advanced cursors. Keep both
                // the decompressed blocks and their cache updates.
                streams.rewind().ok()?;
                Payload::Blocks(streams)
            }
        },
        None => Payload::Blocks(streams),
    };
    Some(Decoded {
        payload,
        charge,
        four,
        rans,
        names,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{
        cram::{
            r#ref::CRAMReferenceSource,
            structure::{CRAMCompressionProfile, CRAMEncodingStrategy},
        },
        util::parallelism,
        CRAMFileWriter, CRAMIterator, PackedRecords, RecordUnpacker, SAMFileHeader, SAMFileWriter,
        SAMRecord, SAMSequenceDictionary, SAMSequenceRecord, SAMTagValue, SortOrder,
        ValidationStringency,
    };
    use std::sync::Weak;

    #[test]
    fn prediction_checks_sizes_and_finishes_compressed_members() {
        use crate::htsjdk::samtools::cram::compression::{
            fqzcomp::FQZCompEncode,
            range::{RangeEncode, RangeParams},
            ExternalCompressor,
        };
        let data: Vec<u8> = (0..2000).map(|i| (i % 8) as u8).collect();
        let fqz = FQZCompEncode::new().compress(&data, &[100; 20]).unwrap();
        assert_eq!(FQZCompDecode::predict(&fqz, data.len()).unwrap(), data);
        assert!(FQZCompDecode::predict(&fqz, data.len() - 1).is_err());
        for flags in [0, 1, 4, 8, 32, 64, 128, 193] {
            let packed = RangeEncode::new()
                .compress(&data, RangeParams::new(flags))
                .unwrap();
            assert_eq!(RangeDecode::predict(&packed).unwrap(), data);
        }
        // A stripe child may have its own length. A tiny parent must not
        // authorize a large allocation.
        assert!(RangeDecode::predict(&[8, 1, 1, 0, 0, 0x82, 0x80, 0x80, 0]).is_err());
        let bz = BZIP2ExternalCompressor::new()
            .compress(&data, None)
            .unwrap();
        assert_eq!(
            BZIP2ExternalCompressor::predict(&bz, data.len()).unwrap(),
            data
        );
        assert!(BZIP2ExternalCompressor::predict(&bz, data.len() - 1).is_err());
        assert!(BZIP2ExternalCompressor::predict(&bz[..bz.len() - 2], data.len()).is_err());
        let mut xz = LZMAExternalCompressor::new()
            .compress(&data, None)
            .unwrap()
            .into_owned();
        assert_eq!(
            LZMAExternalCompressor::predict(&xz, data.len()).unwrap(),
            data
        );
        assert!(LZMAExternalCompressor::predict(&xz, data.len() + 1).is_err());
        assert!(LZMAExternalCompressor::predict(&xz[..xz.len() - 1], data.len()).is_err());
        xz[16] = 23;
        let crc = crc32fast::hash(&xz[12..20]);
        xz[20..24].copy_from_slice(&crc.to_le_bytes());
        assert!(LZMAExternalCompressor::predict(&xz, data.len()).is_err());
    }

    #[test]
    fn speculative_bytes_are_bounded() {
        let mut used = 0;
        for _ in 0..4 {
            used = Charge::next(used).unwrap();
            assert!(used <= 150_000_000);
        }
        assert!(Charge::next(used).is_none());
        assert!(Charge::next(BUDGET - JOB_BYTES + 1).is_none());
        assert!(Charge::next(used - JOB_BYTES).is_some());
    }

    thread_local! {
        /// How many digests of the pool this thread has used.
        pub(super) static DIGESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// How many it has let the pool begin
        pub(super) static BEGUN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// Those of them that begin in a lead
        pub(super) static LEADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    /// Counts the fragments that exist. It drops before the charge.
    pub(super) struct Alive(&'static AtomicUsize);
    impl Alive {
        pub(super) fn new(count: &'static AtomicUsize) -> Self {
            count.fetch_add(1, Ordering::SeqCst);
            Self(count)
        }
    }
    impl Drop for Alive {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    pub(super) static FRAGMENTS: AtomicUsize = AtomicUsize::new(0);
    /// Those without a charge
    pub(super) static LENT: AtomicUsize = AtomicUsize::new(0);
    /// Wait for the end of the jobs that still have a count.
    fn wait_for_none(count: &AtomicUsize) {
        wait_until(|| count.load(Ordering::SeqCst) == 0);
    }
    #[track_caller]
    fn wait_until(done: impl Fn() -> bool) {
        let start = std::time::Instant::now();
        while !done() {
            assert!(start.elapsed().as_secs() < 20);
            std::thread::yield_now();
        }
    }

    /// How many pieces of a digest of this length have been hashed
    pub(super) const LONG: usize = 200 * MIB;
    pub(super) static PIECES: AtomicUsize = AtomicUsize::new(0);

    #[derive(Default)]
    struct Reference {
        calls: Vec<(i32, i32, i32)>,
        fail: usize,
    }

    impl CRAMReferenceSource for Reference {
        fn getReferenceBases(
            &mut self,
            _: &SAMSequenceRecord,
            _: bool,
        ) -> Result<Option<Vec<u8>>, String> {
            Ok(Some(vec![b'A'; 2048]))
        }
        fn getReferenceBasesByRegion(
            &mut self,
            seq: &SAMSequenceRecord,
            start: i32,
            len: i32,
        ) -> Result<Option<Vec<u8>>, String> {
            self.calls.push((seq.getSequenceIndex(), start, len));
            if self.calls.len() == self.fail {
                return Err("failed once".to_owned());
            }
            Ok(Some(vec![b'A'; len as usize]))
        }
    }

    fn file(multi: bool, fallback: bool) -> Vec<u8> {
        make_file(multi, fallback, 10)
    }

    fn make_file(multi: bool, fallback: bool, per_slice: i32) -> Vec<u8> {
        file_with(
            CRAMCompressionProfile::FAST.toStrategy(),
            multi,
            fallback,
            per_slice,
        )
    }

    fn file_with(
        mut strategy: CRAMEncodingStrategy,
        multi: bool,
        fallback: bool,
        per_slice: i32,
    ) -> Vec<u8> {
        strategy.setMinimumSingleReferenceSliceSize(10).unwrap();
        strategy.setReadsPerSlice(per_slice).unwrap();
        let mut header = SAMFileHeader::new();
        let mut seq = SAMSequenceRecord::new("seq", 2048).unwrap();
        let digest = crate::htsjdk::samtools::util::SequenceUtil::calculateMD5String(&[b'A'; 2048]);
        seq.setMd5(Some(&digest));
        header.addSequence(seq).unwrap();
        if multi {
            header
                .addSequence(SAMSequenceRecord::new("other", 2048).unwrap())
                .unwrap();
            header.setSortOrder(SortOrder::unsorted);
        } else {
            header.setSortOrder(SortOrder::coordinate);
        }
        let header = Arc::new(header);
        let mut reference = Reference::default();
        let mut file = Vec::new();
        let mut writer = CRAMFileWriter::withEncodingStrategy(
            strategy,
            &mut file,
            None,
            true,
            &mut reference,
            &header,
            None,
        )
        .unwrap();
        for i in 0..10 * per_slice {
            let mut record = SAMRecord::new(header.clone());
            record.setReadName(format!("r{i}").as_str());
            record
                .setReferenceIndex(if multi { i % 2 } else { 0 })
                .unwrap();
            record.setAlignmentStart(1 + if per_slice == 200 { i } else { 10 * i });
            record.setCigarString("4M");
            record.setReadBases(b"ACGT".to_vec());
            record.setBaseQualities(Some(vec![i as u8 % 40; 4]));
            record
                .setAttribute("ZZ", SAMTagValue::from("sample"))
                .unwrap();
            record
                .setAttribute("XI", SAMTagValue::Integer(300 + i))
                .unwrap();
            if fallback && i == 8 {
                // The name forces a late restart with the original series cursors.
                record.setReadName("n".repeat(4097).as_str());
                record
                    .setAttribute("XA", SAMTagValue::from(vec![1i32, 2, 3]))
                    .unwrap();
            }
            if per_slice == 200 && i % per_slice == 198 {
                record.setAttribute("pa", SAMTagValue::Float(0.75)).unwrap();
                record
                    .setAttribute("XA", SAMTagValue::from("x".repeat(100_000)))
                    .unwrap();
                record
                    .setAttribute("XB", SAMTagValue::from(vec![1i32, -3]))
                    .unwrap();
                record.setAttribute("SA", SAMTagValue::from("")).unwrap();
            }
            writer.addAlignment(record).unwrap();
        }
        writer.close().unwrap();
        drop(writer);
        file
    }

    #[test]
    fn small_embedded_slices_reuse_an_independent_decoder() {
        use crate::htsjdk::samtools::cram::{
            build::{CRAMReferenceRegion, CramContainerIterator},
            compression::rans::{RANSNx16Encode, RANSNx16Params},
            io::InputStreamUtils,
            structure::{CompressionHeader, CompressionHeaderEncodingMap},
        };
        let bytes = file(false, false);
        let containers =
            CramContainerIterator::new(InputStreamUtils::fromReader(bytes.as_slice())).unwrap();
        let header = containers.sharedSamFileHeader();
        let embedded = CompressionHeader::withFlags(
            CompressionHeaderEncodingMap::new(&CRAMEncodingStrategy::new()).unwrap(),
            true,
            true,
            false,
        );
        let mut source = Reference::default();
        let mut region = CRAMReferenceRegion::new(&mut source, header.getSequenceDictionary());
        let mut encoder = RANSNx16Encode::new();
        let mut first = None;
        let mut reused = 0;
        for (i, container) in containers.enumerate() {
            let bases = vec![b"ACGT"[i % 4]; 94];
            let data = encoder.compress(&bases, RANSNx16Params::new(0)).unwrap();
            let mut container = container.unwrap();
            let slice = &mut container.getSlicesMut()[0];
            slice
                .setEmbeddedReferenceBlock(
                    Block::createExternalBlock(Method::RANSNx16, 500, data, bases.len() as i32)
                        .unwrap(),
                )
                .unwrap();
            slice
                .prepare_reference(&embedded, &mut region, |_, _| unreachable!())
                .unwrap();
            assert_eq!(region.getCurrentReferenceBases(), Some(bases.as_slice()));
            let current = CompressorCache::embedded_decoder().unwrap();
            if let Some(first) = &first {
                assert!(Rc::ptr_eq(first, &current));
                reused += 1;
            } else {
                first = Some(current);
            }
        }
        assert_eq!(reused, 9);
        assert!(source.calls.is_empty());
    }

    #[test]
    fn a_rare_tag_does_not_restart_its_slice() {
        use crate::htsjdk::samtools::cram::{build::CramContainerIterator, io::InputStreamUtils};
        let bytes = make_file(false, false, 200);
        let mut source = Reference::default();
        let mut iter =
            CRAMIterator::fromReader(bytes.as_slice(), &mut source, ValidationStringency::SILENT)
                .unwrap();
        let containers =
            CramContainerIterator::new(InputStreamUtils::fromReader(bytes.as_slice())).unwrap();
        let mut packed = 0;
        let mut cache = CompressorCache::new();
        for container in containers {
            for slice in container.unwrap().getSlices() {
                if matches!(slice.read_payload(&mut cache).unwrap(), Payload::Records(_)) {
                    packed += 1;
                }
            }
        }
        assert_eq!(packed, 10);
        for i in 0..2000 {
            let record = iter.nextRecord().unwrap().unwrap();
            if i % 200 == 198 {
                assert_eq!(record.getFloatAttribute("pa").unwrap(), Some(0.75));
                assert_eq!(
                    record.getStringAttribute("XA").unwrap().unwrap().len(),
                    100_000
                );
                assert_eq!(record.getStringAttribute("SA").unwrap(), Some(""));
                assert_eq!(
                    record.getAttribute("XB").unwrap(),
                    Some(&SAMTagValue::from(vec![1i32, -3]))
                );
            }
        }
        assert!(iter.nextRecord().unwrap().is_none());
    }

    #[test]
    fn packed_and_restarted_series_make_the_same_reference_requests() {
        use crate::htsjdk::samtools::cram::{
            build::{CRAMReferenceRegion, CramContainerIterator},
            io::InputStreamUtils,
        };
        for fallback in [false, true] {
            let bytes = file(true, fallback);
            let mut containers =
                CramContainerIterator::new(InputStreamUtils::fromReader(bytes.as_slice())).unwrap();
            let header = containers.sharedSamFileHeader();
            let container = containers.next().unwrap().unwrap();
            let slice = &container.getSlices()[0];
            assert!(slice
                .getAlignmentContext()
                .getReferenceContext()
                .isMultiRef());
            let payload = slice.read_payload(&mut CompressorCache::new()).unwrap();
            assert_eq!(matches!(payload, Payload::Records(_)), !fallback);
            let policy = ValidationStringency::STRICT;
            for fail in [0, 1, 2, 7] {
                let mut source = Reference {
                    fail,
                    ..Reference::default()
                };
                let ordinary = container.getSAMRecords(
                    policy,
                    &mut CRAMReferenceRegion::new(&mut source, header.getSequenceDictionary()),
                    &mut CompressorCache::new(),
                    header.clone(),
                );
                let mut read = Reference {
                    fail,
                    ..Reference::default()
                };
                let mut iter =
                    CRAMIterator::fromReader(bytes.as_slice(), &mut read, policy).unwrap();
                match ordinary {
                    Ok(records) => {
                        assert_eq!(records.len(), 10);
                        for expected in records {
                            let actual = iter.nextRecord().unwrap().unwrap();
                            assert_eq!(
                                actual.getSAMString().unwrap(),
                                expected.getSAMString().unwrap()
                            );
                        }
                    }
                    Err(e) => {
                        assert!(iter
                            .nextRecord()
                            .unwrap_err()
                            .to_string()
                            .contains(&e.to_string()));
                    }
                }
                drop(iter);
                assert_eq!(source.calls.len(), if fail == 0 { 10 } else { fail });
                assert_eq!(read.calls, source.calls);
            }
        }
    }

    #[test]
    fn advancing_materializes_the_tail_and_keeps_borrowed_edits() {
        let bytes = file(false, false);
        let mut source = Reference::default();
        let mut iter =
            CRAMIterator::fromReader(bytes.as_slice(), &mut source, ValidationStringency::STRICT)
                .unwrap();
        iter.nextRecordMut().unwrap().unwrap().setReadName("edited");
        iter.setValidationStringency(ValidationStringency::SILENT);
        assert!(iter.advanceToAlignmentInContainer(0, 81).unwrap());
        let last = iter.nextRecordMut().unwrap().unwrap();
        assert_eq!(last.getReadName(), Some("r8"));
        assert_eq!(last.getValidationStringency(), ValidationStringency::STRICT);
        assert!(iter.advanceToAlignmentInContainer(0, 1).unwrap());
        assert_eq!(
            iter.nextRecord().unwrap().unwrap().getReadName(),
            Some("edited")
        );
        drop(iter);
        assert_eq!(source.calls.len(), 1);
    }

    /// Wait for each job just after submit, or do no work on a result
    /// until its frame has been read. The reference must see the same calls.
    #[test]
    fn the_pool_decodes_without_looking_up_reference_bases() {
        let path = std::env::temp_dir().join(format!("cram-ahead-{}", std::process::id()));
        let bytes = file(false, false);
        std::fs::write(&path, &bytes).unwrap();
        let trace = |eager: Option<bool>, fail, limit| {
            let mut source = Reference {
                fail,
                ..Reference::default()
            };
            let policy = ValidationStringency::SILENT;
            let mut taken = None;
            let mut iter = if let Some(eager) = eager {
                let (reader, mut ahead) = Ahead::new(File::open(&path).unwrap());
                static OWN: AtomicUsize = AtomicUsize::new(0);
                ahead.used = &OWN;
                ahead.eager = eager;
                taken = Some(ahead.taken.clone());
                let mut iter = CRAMIterator::fromReader(reader, &mut source, policy).unwrap();
                iter.read_ahead(ahead);
                iter
            } else {
                CRAMIterator::fromReader(bytes.as_slice(), &mut source, policy).unwrap()
            };
            let mut reads = Vec::new();
            for _ in 0..limit {
                match iter.nextRecord() {
                    Ok(Some(r)) => {
                        let mut batch = PackedRecords::new();
                        assert!(batch.push(&r));
                        let mut unpacker = RecordUnpacker::new();
                        let text = r.getSAMString().unwrap();
                        assert_eq!(unpacker.unpack(&batch, 0).getSAMString().unwrap(), text);
                        reads.push(text);
                    }
                    Ok(None) => break,
                    Err(e) => reads.push(e.to_string()),
                }
            }
            iter.close();
            drop(iter);
            if let Some(taken) = taken {
                assert_eq!(taken.get(), if limit == 1 { 1 } else { 10 });
            }
            (reads, source.calls)
        };
        let mut random = crate::testing::Random::new(42);
        for fail in [0, 1, 2, 3 + random.below(7)] {
            for limit in [1, 101] {
                let plain = trace(None, fail, limit);
                assert_eq!(plain.1.len(), if limit == 1 { 1 } else { 10 });
                assert_eq!(trace(Some(true), fail, limit), plain);
                let _late = parallelism::reserve(threads());
                assert_eq!(trace(Some(false), fail, limit), plain);
            }
        }
        // The transport is local. The first record needs one MD5 lookup.
        // Dropping the iterator must not issue requests for future slices.
        for predict in [false, true] {
            let mut requests = Vec::new();
            let mut source =
                crate::htsjdk::samtools::cram::r#ref::ReferenceSource::withOpener(None, |url| {
                    requests.push(url.to_owned());
                    Ok(Some(vec![b'A'; 2048]))
                });
            let (reader, ahead) = Ahead::new(File::open(&path).unwrap());
            let mut iter =
                CRAMIterator::fromReader(reader, &mut source, ValidationStringency::SILENT)
                    .unwrap();
            if predict {
                iter.read_ahead(ahead);
            }
            let digest = iter
                .getSAMFileHeader()
                .getSequenceDictionary()
                .getSequenceByIndex(0)
                .unwrap()
                .getMd5()
                .unwrap()
                .to_owned();
            assert!(iter.nextRecord().unwrap().is_some());
            drop(iter);
            drop(source);
            assert_eq!(requests.len(), 1);
            assert!(requests[0].contains(&digest));
        }
        let mut nested = Ordered::new();
        nested.submit(move || {
            let enabled = Ahead::enabled(&File::open(&path).unwrap());
            std::fs::remove_file(path).unwrap();
            enabled
        });
        assert_eq!(nested.take(), Some(false));
    }

    #[test]
    fn the_prediction_goes_on_behind_a_container_without_a_job() {
        static OWN: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("cram-ahead-behind-{}", std::process::id()));
        // The first of the ten containers has one more block than the others.
        std::fs::write(&path, file(false, true)).unwrap();
        let read = |large: bool, others: usize| {
            let mut source = Reference::default();
            let policy = ValidationStringency::SILENT;
            let (reader, mut ahead) = Ahead::new(File::open(&path).unwrap());
            ahead.used = &OWN;
            let taken = ahead.taken.clone();
            let mut iter = CRAMIterator::fromReader(reader, &mut source, policy).unwrap();
            if !large {
                let (first, version) = (iter.getFirstContainerOffset(), iter.getCramHeader());
                ahead.version = version.getCRAMVersion();
                ahead.most = ahead.peek(first as u64).unwrap().len - 1;
            }
            iter.read_ahead(ahead);
            let mut charges: Vec<_> = (0..others).map(|_| Charge::acquire(&OWN)).collect();
            assert!(charges.iter().all(Option::is_some));
            let mut reads = Vec::new();
            while let Some(record) = iter.nextRecord().unwrap() {
                reads.push(record.getSAMString().unwrap());
                if reads.len() == 45 {
                    charges.clear();
                }
            }
            drop(iter);
            (reads, source.calls, taken.get())
        };
        let (reads, calls, taken) = read(true, 0);
        // The job of the first container has only blocks.
        assert_eq!((reads.len(), calls.len(), taken), (100, 10, 9));
        for (large, others, expected) in [(false, 0, 9), (true, 4, 5), (true, 3, 9)] {
            assert_eq!(
                read(large, others),
                (reads.clone(), calls.clone(), expected)
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    /// A later table may leave out a part of its range. Its symbols are then those
    /// of the slices before, also if a job has decoded them.
    #[test]
    fn a_job_leaves_the_tables_of_its_slice_to_the_reader() {
        use crate::htsjdk::samtools::cram::{
            build::CramContainerIterator,
            io::InputStreamUtils,
            structure::{CompressorDescriptor, DataSeries},
        };
        for (version, method) in [
            (CRAMVersion::new(3, 0), Method::RANS),
            (CRAMVersion::new(3, 1), Method::RANSNx16),
        ] {
            let mut strategy = CRAMCompressionProfile::FAST.toStrategy();
            strategy.setCramVersion(version).unwrap();
            strategy.setTrialCandidatesMap(None);
            let codecs = strategy.getCompressorMapMut().unwrap();
            codecs.insert(
                DataSeries::QS_QualityScore,
                CompressorDescriptor::withArg(method, 0),
            );
            let bytes = file_with(strategy, false, false, 10);
            let mut containers =
                CramContainerIterator::new(InputStreamUtils::fromReader(bytes.as_slice())).unwrap();
            let container = containers.next().unwrap().unwrap();
            let start = container.getContainerByteOffset() as usize;
            let next = containers.next().unwrap().unwrap();
            let end = next.getContainerByteOffset() as usize;

            // No symbol has a share of the range, so all come from before.
            let mut probe = vec![0; 1];
            if method == Method::RANS {
                probe.extend(219i32.to_le_bytes());
                probe.extend(16i32.to_le_bytes());
                probe.extend([0; 3]);
            } else {
                probe.extend([16, 1, 0, 0]);
            }
            for state in 0..54i32 {
                probe.extend((state * 0x0123_4567).to_le_bytes());
            }
            let left = |cache: &mut CompressorCache| {
                let codec = cache.getCompressorForMethod(method, -1).unwrap();
                codec.uncompress(&probe).unwrap()
            };

            let slice = &container.getSlices()[0];
            let mut ordinary = CompressorCache::new();
            assert!(slice.read_payload(&mut ordinary).is_ok());
            static OWN: AtomicUsize = AtomicUsize::new(0);
            let charge = Arc::new(Charge::acquire(&OWN).unwrap());
            let decoded = decode(&bytes[start..end], version, charge).unwrap();
            let mut predicted = CompressorCache::new();
            decoded.accept(slice, &mut predicted).unwrap();
            let expected = left(&mut ordinary);
            assert_eq!(left(&mut predicted), expected);
            assert_ne!(left(&mut CompressorCache::new()), expected);
        }
    }

    /// Bases without a pattern
    fn sequence(random: &mut crate::testing::Random, length: usize) -> Vec<u8> {
        (0..length).map(|_| random.pick(b"ACGT")).collect()
    }

    /// A file with one slice of ten reads for each reference and span
    fn spans(bases: &[Vec<u8>], slices: &[(usize, Range<usize>)]) -> Vec<u8> {
        struct Whole<'a>(&'a [Vec<u8>]);
        impl CRAMReferenceSource for Whole<'_> {
            fn getReferenceBases(
                &mut self,
                seq: &SAMSequenceRecord,
                _: bool,
            ) -> Result<Option<Vec<u8>>, String> {
                Ok(Some(self.0[seq.getSequenceIndex() as usize].clone()))
            }
            fn getReferenceBasesByRegion(
                &mut self,
                seq: &SAMSequenceRecord,
                start: i32,
                length: i32,
            ) -> Result<Option<Vec<u8>>, String> {
                let bases = &self.0[seq.getSequenceIndex() as usize][start as usize..];
                Ok(Some(bases[..bases.len().min(length as usize)].to_vec()))
            }
        }
        let mut strategy = CRAMCompressionProfile::FAST.toStrategy();
        strategy.setMinimumSingleReferenceSliceSize(10).unwrap();
        strategy.setReadsPerSlice(10).unwrap();
        let mut header = SAMFileHeader::new();
        for (i, bases) in bases.iter().enumerate() {
            let name = format!("seq{i}");
            let seq = SAMSequenceRecord::new(&name, bases.len() as i32).unwrap();
            header.addSequence(seq).unwrap();
        }
        header.setSortOrder(SortOrder::unsorted);
        let header = Arc::new(header);
        let (mut file, mut source) = (Vec::new(), Whole(bases));
        let mut writer = CRAMFileWriter::withEncodingStrategy(
            strategy,
            &mut file,
            None,
            true,
            &mut source,
            &header,
            None,
        )
        .unwrap();
        for (i, (index, span)) in slices.iter().enumerate() {
            for j in 0..10 {
                let start = [span.start, span.end - 4, span.start + 7 * j][j.min(2)];
                let mut record = SAMRecord::new(header.clone());
                record.setReadName(format!("r{i}.{j}").as_str());
                record.setReferenceIndex(*index as i32).unwrap();
                record.setAlignmentStart(start as i32 + 1);
                record.setCigarString("4M");
                record.setReadBases(bases[*index][start..start + 4].to_vec());
                record.setBaseQualities(Some(vec![30; 4]));
                writer.addAlignment(record).unwrap();
            }
        }
        writer.close().unwrap();
        drop(writer);
        file
    }

    /// The same file with another reference digest in some slices
    fn with_wrong_digests(file: &[u8], wrong: &[usize]) -> Vec<u8> {
        use crate::htsjdk::samtools::cram::{build::CramContainerIterator, io::InputStreamUtils};
        let containers = CramContainerIterator::new(InputStreamUtils::fromReader(file)).unwrap();
        let version = containers.getCramHeader().unwrap().getCRAMVersion();
        let mut out = Vec::new();
        let mut end = 0;
        for (i, container) in containers.enumerate() {
            let mut container = container.unwrap();
            let offset = container.getContainerByteOffset() as usize;
            if i == 0 {
                out.extend(&file[..offset]);
            }
            let mut old = Vec::new();
            container.write(&version, &mut old).unwrap();
            assert_eq!(file[offset..offset + old.len()], old);
            end = offset + old.len();
            if wrong.contains(&i) {
                container.getSlicesMut()[0].getReferenceMD5Mut()[3] ^= 1;
                container.write(&version, &mut out).unwrap();
            } else {
                out.extend(old);
            }
        }
        // The container for the end of the file
        out.extend(&file[end..]);
        out
    }

    /// What a source answers from one of its calls on
    #[derive(Clone, Copy, Debug)]
    enum Answer {
        Right,
        LowerCase,
        Short(usize),
        Changed(usize),
        Failure,
        Nothing,
    }

    struct Changing<'a> {
        bases: &'a [Vec<u8>],
        calls: Vec<(i32, i32, i32)>,
        /// The answers to the calls from the first number up to the second one
        odd: (Range<usize>, Answer),
        lends: bool,
        /// The contig that it keeps
        contig: Option<(i32, Arc<Vec<u8>>)>,
        /// All arrays that it has lent
        lent: Rc<RefCell<Vec<Weak<Vec<u8>>>>>,
    }
    impl<'a> Changing<'a> {
        fn new(bases: &'a [Vec<u8>], odd: (Range<usize>, Answer), lends: bool) -> Self {
            Self {
                bases,
                calls: Vec::new(),
                odd,
                lends,
                contig: None,
                lent: Rc::default(),
            }
        }
    }
    impl CRAMReferenceSource for Changing<'_> {
        fn getReferenceBases(
            &mut self,
            _: &SAMSequenceRecord,
            _: bool,
        ) -> Result<Option<Vec<u8>>, String> {
            unreachable!()
        }
        fn getReferenceBasesByRegion(
            &mut self,
            seq: &SAMSequenceRecord,
            start: i32,
            length: i32,
        ) -> Result<Option<Vec<u8>>, String> {
            let call = self.calls.len();
            self.calls.push((seq.getSequenceIndex(), start, length));
            let all = &self.bases[seq.getSequenceIndex() as usize];
            let end = all.len().min((start + length) as usize);
            let mut bases = all[start as usize..end].to_vec();
            if self.odd.0.contains(&call) {
                match self.odd.1 {
                    Answer::Right => {}
                    Answer::LowerCase => bases.make_ascii_lowercase(),
                    Answer::Short(n) => bases.truncate(bases.len().saturating_sub(n).max(1)),
                    Answer::Changed(at) => {
                        let at = at % bases.len();
                        bases[at] = if bases[at] == b'A' { b'C' } else { b'A' };
                    }
                    Answer::Failure => return Err("not now".to_owned()),
                    Answer::Nothing => return Ok(None),
                }
            }
            Ok(Some(bases))
        }
        /// The same answers, but from the array of the whole contig, or of another version of it
        fn regionBases(
            &mut self,
            seq: &SAMSequenceRecord,
            start: i32,
            length: i32,
        ) -> Result<Option<ReferenceBases>, String> {
            let bases = self.getReferenceBasesByRegion(seq, start, length)?;
            let bases = match bases {
                Some(bases) if self.lends => bases,
                copy => return Ok(copy.map(ReferenceBases::from)),
            };
            let index = seq.getSequenceIndex();
            if self
                .contig
                .as_ref()
                .is_none_or(|(known, _)| *known != index)
            {
                let contig = Arc::new(self.bases[index as usize].clone());
                self.lent.borrow_mut().push(Arc::downgrade(&contig));
                self.contig = Some((index, contig));
            }
            let mut contig = Arc::clone(&self.contig.as_ref().unwrap().1);
            let range = start as usize..start as usize + bases.len();
            if contig[range.clone()] != bases {
                let mut other = contig.to_vec();
                other[range.clone()].copy_from_slice(&bases);
                contig = Arc::new(other);
                self.lent.borrow_mut().push(Arc::downgrade(&contig));
            }
            Ok(Some(ReferenceBases::lend(&contig, range)))
        }
    }

    /// How the digests ahead are made in a test
    #[derive(Clone, Copy, Debug)]
    struct Limits {
        least: usize,
        window: usize,
        room: usize,
    }

    static DIGEST_BUDGET: AtomicUsize = AtomicUsize::new(0);

    /// All records and errors, the requests, and how many digests the pool has supplied
    #[allow(clippy::type_complexity)]
    fn read_spans(
        path: &std::path::Path,
        bases: &[Vec<u8>],
        odd: (Range<usize>, Answer),
        lends: bool,
        limits: Option<Limits>,
        stop: usize,
    ) -> (Vec<String>, Vec<(i32, i32, i32)>, usize) {
        // The budget and the fragments belong to one reader at a time.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        // The source and the region have the same contig, unless the answer is another version.
        let own = if matches!(odd.1, Answer::Right) { 1 } else { 2 };
        let mut source = Changing::new(bases, odd, lends);
        let lent = Rc::clone(&source.lent);
        let contigs = || {
            lent.borrow()
                .iter()
                .filter(|c| c.strong_count() > 0)
                .count()
        };
        DIGESTS.set(0);
        BEGUN.set(0);
        let policy = ValidationStringency::SILENT;
        let mut iter = if let Some(limits) = limits {
            let (reader, mut ahead) = Ahead::new(File::open(path).unwrap());
            ahead.used = &DIGEST_BUDGET;
            (ahead.least, ahead.window) = (limits.least, limits.window);
            ahead.room = limits.room;
            let mut iter = CRAMIterator::fromReader(reader, &mut source, policy).unwrap();
            iter.read_ahead(ahead);
            iter
        } else {
            let file = BufReader::new(File::open(path).unwrap());
            CRAMIterator::fromReader(file, &mut source, policy).unwrap()
        };
        let mut reads = Vec::new();
        for _ in 0..stop {
            match iter.nextRecord() {
                Ok(Some(record)) => reads.push(record.getSAMString().unwrap()),
                Ok(None) => break,
                Err(e) => {
                    reads.push(format!("{}: {e}", e.className()));
                    wait_for_none(&FRAGMENTS);
                    wait_for_none(&LENT);
                }
            }
            // Only a charge keeps another one. A job lets go of it after the piece that it is at.
            wait_until(|| contigs() <= own + FRAGMENTS.load(Ordering::SeqCst));
            let used = DIGEST_BUDGET.load(Ordering::SeqCst);
            let fragments = FRAGMENTS.load(Ordering::SeqCst);
            assert!(used <= BUDGET && fragments * JOB_BYTES <= used);
        }
        drop(iter);
        wait_for_none(&FRAGMENTS);
        wait_for_none(&LENT);
        wait_for_none(&DIGEST_BUDGET);
        source.contig = None;
        assert_eq!(contigs(), 0);
        (reads, source.calls, DIGESTS.get())
    }

    #[test]
    fn a_digest_that_nobody_needs_ends_soon() {
        static OWN: AtomicUsize = AtomicUsize::new(0);
        static ALIVE: AtomicUsize = AtomicUsize::new(0);
        let bases = Arc::new(vec![b'A'; LONG]);
        let submit = || {
            SliceDigest::submit(Hashed {
                lead: Arc::default(),
                skip: 0,
                fragment: Arc::new(Fragment {
                    _alive: Alive::new(&ALIVE),
                    charge: Some(Charge::acquire(&OWN).unwrap()),
                    index: 0,
                    start: 0,
                    bases: bases.clone(),
                }),
                range: 0..bases.len(),
            })
        };
        let mut digest = Some(submit());
        // With one thread the job starts only when somebody waits for it. The other tests can
        // fill the pool, which then does not take it.
        for turn in 1.. {
            if threads() == 1 || PIECES.load(Ordering::SeqCst) > 0 {
                break;
            }
            if turn % 10_000 == 0 {
                drop(digest.take());
                wait_for_none(&OWN);
                digest = Some(submit());
            }
            std::thread::yield_now();
        }
        drop(digest);
        // The job ends with the piece that it has begun, and then the bases are free.
        let pieces = PIECES.load(Ordering::SeqCst);
        wait_for_none(&ALIVE);
        wait_for_none(&OWN);
        assert_eq!(Arc::strong_count(&bases), 1);
        assert!(PIECES.load(Ordering::SeqCst) <= pieces + 1);
    }

    #[test]
    fn a_lent_contig_goes_when_the_region_has_other_bases() {
        let mut random = crate::testing::Random::new(79);
        let bases: Vec<_> = (0..2).map(|_| sequence(&mut random, 5000)).collect();
        let mut dictionary = SAMSequenceDictionary::new();
        for name in ["a", "b"] {
            let record = SAMSequenceRecord::new(name, 5000).unwrap();
            dictionary.addSequence(record).unwrap();
        }
        type Step = fn(&mut CRAMReferenceRegion<'_>) -> Result<(), String>;
        let steps: [(Step, bool, bool); 5] = [
            (|r| r.fetchReferenceBasesByRegion(0, 50, 400), true, true),
            (|r| r.fetchReferenceBasesByRegion(0, 5000, 1), false, true),
            (|r| r.fetchReferenceBasesByRegion(1, 100, 900), true, false),
            (
                |r| {
                    r.setEmbeddedReferenceBases(vec![b'A'; 900], 0, 100)
                        .map_err(|e| e.to_string())
                },
                true,
                false,
            ),
            // The third request fails.
            (|r| r.fetchReferenceBasesByRegion(1, 7, 900), false, true),
        ];
        let path = std::env::current_exe().unwrap();
        for (i, (step, fine, stays)) in steps.into_iter().enumerate() {
            let odd = [Answer::Right, Answer::Failure][(i == 4) as usize];
            let mut source = Changing::new(&bases, (1..2, odd), true);
            let lent = Rc::clone(&source.lent);
            let mut ahead = Ahead::new(File::open(&path).unwrap()).1;
            let mut region = CRAMReferenceRegion::new(&mut source, &dictionary);
            region.fetchReferenceBasesByRegion(0, 100, 900).unwrap();
            ahead.replace_fragment(&region, true);
            let digest = || {
                Some(SliceDigest::submit(Hashed {
                    lead: Arc::default(),
                    skip: 0,
                    fragment: ahead.fragment.clone().unwrap(),
                    range: 0..5000,
                }))
            };
            let next = Preview {
                offset: 0,
                prefix: [0; 64],
                len: 0,
                suitable: false,
                single: true,
                alignment: AlignmentContext::MULTIPLE_REFERENCE_CONTEXT,
                digest: digest(),
            };
            (ahead.digest, ahead.known) = (digest(), [next].into());
            region.ahead = Some(&mut ahead);
            assert_eq!(step(&mut region).is_ok(), fine, "{i}");
            drop(region);
            let digests = [&ahead.digest, &ahead.known[0].digest].map(Option::is_some);
            assert_eq!(
                (ahead.fragment.is_some(), digests),
                (stays, [stays; 2]),
                "{i}"
            );
            drop(source);
            wait_until(|| lent.borrow()[0].strong_count() == stays as usize);
        }
    }

    #[test]
    fn a_changed_base_in_the_lead_is_found() {
        let mut random = crate::testing::Random::new(78);
        let name = format!("cram-digest-lead-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let bases = vec![sequence(&mut random, 20_000)];
        // The bases of the first slice are the fragment, which the fourth one still needs when the
        // third one saves the bases before it. All others begin in that lead.
        let mut slices: Vec<_> = [500, 600, 100, 610].map(|start| (0, start..19_000)).into();
        slices.extend((0..12).map(|i| (0, 110 + 30 * i..19_000 + i)));
        std::fs::write(&path, spans(&bases, &slices)).unwrap();
        let error = "htsjdk.samtools.cram.CRAMException: The MD5 for the reference failed";
        for call in 0..slices.len() {
            for at in [0, 9, 10_000] {
                let odd = (call..call + 1, Answer::Changed(at));
                let expected = read_spans(&path, &bases, odd.clone(), false, None, usize::MAX);
                assert!(expected.0.iter().any(|read| read.starts_with(error)));
                let limits = Some(Limits {
                    least: 1000,
                    window: 2000,
                    room: JOB_BYTES,
                });
                LEADS.set(0);
                let ahead = read_spans(&path, &bases, odd, false, limits, usize::MAX);
                assert_eq!((ahead.0, ahead.1), (expected.0, expected.1), "{call} {at}");
                // Each slice before the change that begins in the lead has had its digest ahead.
                let least = if threads() > 1 {
                    call.saturating_sub(4)
                } else {
                    0
                };
                assert!(LEADS.get() >= least, "{call} {}", LEADS.get());
            }
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn digests_ahead_change_no_result_and_no_request() {
        let mut random = crate::testing::Random::new(77);
        let name = format!("cram-digests-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let bases: Vec<_> = (0..3).map(|_| sequence(&mut random, 40_000)).collect();
        let (mut used, mut begun, mut failed) = ([[0; 5]; 3], [[0; 5]; 3], 0);
        for round in 0..crate::testing::rounds(150) {
            let kind = round % 5;
            let outer = random.below(500)..39_000 + random.below(1000);
            let mut slices = Vec::new();
            for i in 0..6 + random.below(12) {
                // Overlapping spans, nested ones, equal ones, another sequence for each slice, any
                let (index, span) = match kind {
                    0 => (0, random.below(900)..38_000 + random.below(2000)),
                    1 => (0, outer.start + 700 * i..outer.end - 800 * i),
                    2 => (0, outer.clone()),
                    3 => (i % 3, random.below(900)..38_000 + random.below(2000)),
                    _ => {
                        let start = random.below(39_000);
                        let length = 100 + random.below(39_900 - start);
                        (random.below(3), start..start + length)
                    }
                };
                slices.push((index, span));
            }
            let mut file = spans(&bases, &slices);
            let last = slices.len() - 1;
            let wrong = match round / 5 % 6 {
                0 => vec![0],
                1 => vec![last / 2],
                2 => vec![last],
                3 => vec![last / 2, last / 2 + 1],
                _ => vec![],
            };
            if !wrong.is_empty() {
                file = with_wrong_digests(&file, &wrong);
            }
            std::fs::write(&path, &file).unwrap();
            let from = random.below(slices.len());
            let odd = match random.below(9) {
                0 => Answer::LowerCase,
                1 => Answer::Short(1 + random.below(3000)),
                2..=4 => Answer::Changed(random.below(40_000)),
                5 => Answer::Failure,
                6 => Answer::Nothing,
                _ => Answer::Right,
            };
            let odd = (from..from + 1 + random.below(4), odd);
            let stop = if random.one_in(8) {
                random.below(100)
            } else {
                usize::MAX
            };
            let (reads, calls, none) = read_spans(&path, &bases, odd.clone(), false, None, stop);
            assert_eq!(none, 0);
            let lent = read_spans(&path, &bases, odd.clone(), true, None, stop);
            assert_eq!((&lent.0, &lent.1), (&reads, &calls));
            // Copies, contigs that a charge covers, and those that are too large for one
            for (way, window, lends, room) in [
                (0, 2000, false, JOB_BYTES),
                (0, 300, false, JOB_BYTES),
                (1, 300, true, JOB_BYTES),
                (2, 300, true, 0),
            ] {
                let least = 1000;
                let limits = Limits {
                    least,
                    window,
                    room,
                };
                let ahead = read_spans(&path, &bases, odd.clone(), lends, Some(limits), stop);
                let what = format!("{round} {slices:?} {wrong:?} {odd:?} {stop} {limits:?}");
                assert_eq!(ahead.0, reads, "{what}");
                assert_eq!(ahead.1, calls, "{what}");
                used[way][kind] += ahead.2;
                begun[way][kind] += BEGUN.get();
            }
            failed += reads.iter().filter(|text| text.contains("MD5")).count();
        }
        std::fs::remove_file(&path).unwrap();
        // In the fourth layout only every third slice is on the same sequence. Two threads have
        // three digests ahead, which is just enough to reach it.
        for (way, used) in used.iter().enumerate() {
            for (kind, &n) in used.iter().enumerate() {
                if (way, kind) == (2, 3) {
                    // Nothing keeps the contig until it comes again, so no job is of use.
                    assert_eq!((n, begun[way][kind]), (0, 0));
                    continue;
                }
                assert!(n >= 20 || threads() == 1, "{way} {used:?}");
            }
        }
        assert!(failed > 50, "{failed}");
    }
}
