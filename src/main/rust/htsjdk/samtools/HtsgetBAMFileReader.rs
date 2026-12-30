//! Streaming BAM reader for htsget tickets. Construction requests the header
//! and probes POST support. Each subsequent iterator opens independent data
//! streams. GET interval requests are issued only as their predecessors end.
//!
//! Filtering uses lazy BAM fields. As with the local SamReader adapter, accepted
//! records materialize on conversion to SAMRecord. Async queries also prefetch
//! by base count. A direct getIndex returns None, while the non-null indexing
//! trait reports unsupported access.
#![allow(non_snake_case)]

use super::{
    filter::SamRecordFilter,
    util::{
        htsget::{
            HtsgetClass, HtsgetDataStream, HtsgetFormat, HtsgetHttpRequest, HtsgetPOSTRequest,
            HtsgetRequest, HtsgetRequestError,
        },
        zip::InflaterFactory,
        AsyncBlockCompressedInputStream, BinaryCodec, BlockCompressedInputStream, BlockGunzipper,
        CloseableIterator, CoordMath, HttpTransport, Interval, IteratorError, Locatable,
        NativeHttpTransport, SAMRecordPrefetchError, SAMRecordPrefetchingIterator,
    },
    BAMFileReader, BAMFileReaderError, BAMFileSpan, BAMIndex, BAMIteratorFilter, BAMReaderIndex,
    BAMRecord, BAMRecordCodec, BAMStartingAtIteratorFilter, FilteringIteratorState,
    PrimitiveSamReader, QueryInterval, ReaderImplementation, SAMException, SAMFileHeader,
    SAMFileSource, SAMRecord, SAMRecordError, SAMRecordFactory, SamReadIterator, SamReaderError,
    SamReaderIndexing, SamReaderType, ValidationStringency,
};
use std::{
    any::Any,
    cell::RefCell,
    collections::VecDeque,
    io::Read,
    rc::{Rc, Weak},
    sync::{Arc, Mutex, RwLock},
};

type Result<T> = std::result::Result<T, SamReaderError>;
type Factory = Arc<dyn SAMRecordFactory + Send + Sync>;
type Source = Arc<dyn Any + Send + Sync>;
trait ActiveIterator: CloseableIterator<Item = Result<SAMRecord>> {
    fn try_close(&mut self) -> Result<()>;
}
type Active = RefCell<Box<dyn ActiveIterator>>;

#[derive(Clone)]
struct Options {
    eager: bool,
    policy: ValidationStringency,
    origin: Option<Source>,
    factory: Factory,
    crc: bool,
}

struct Settings {
    endpoint: String,
    header: Arc<SAMFileHeader>,
    inflater: InflaterFactory,
    transport: Arc<dyn HttpTransport>,
    options: RwLock<Options>,
}

pub struct HtsgetBAMFileReader {
    settings: Arc<Settings>,
    asynchronous: bool,
    use_post: bool,
    iterators: Vec<Weak<Active>>,
}

impl HtsgetBAMFileReader {
    pub const HTSGET_SCHEME: &'static str = "htsget";
    const READAHEAD_LIMIT: i32 = 500_000;

    pub fn convertHtsgetUriToHttps(uri: &str) -> Result<String> {
        Ok(HtsgetRequest::changeScheme(uri, "https")?)
    }
    pub fn convertHtsgetUriToHttp(uri: &str) -> Result<String> {
        Ok(HtsgetRequest::changeScheme(uri, "http")?)
    }
    pub fn fromHtsgetURI(
        source: &str,
        eager: bool,
        policy: ValidationStringency,
        factory: Factory,
        asynchronous: bool,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        Self::fromHtsgetURIWithTransport(
            source,
            eager,
            policy,
            factory,
            asynchronous,
            inflater,
            Arc::new(NativeHttpTransport),
        )
    }
    /// HTSJDK retries with HTTP only after a RuntimeIOException from HTTPS.
    pub fn fromHtsgetURIWithTransport(
        source: &str,
        eager: bool,
        policy: ValidationStringency,
        factory: Factory,
        asynchronous: bool,
        inflater: InflaterFactory,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self> {
        let endpoint = Self::convertHtsgetUriToHttps(source)?;
        match Self::withTransport(
            &endpoint,
            eager,
            policy,
            factory.clone(),
            asynchronous,
            inflater,
            transport.clone(),
        ) {
            Err(e) if e.className() == "htsjdk.samtools.util.RuntimeIOException" => {
                let endpoint = Self::convertHtsgetUriToHttp(source)?;
                Self::withTransport(
                    &endpoint,
                    eager,
                    policy,
                    factory,
                    asynchronous,
                    inflater,
                    transport,
                )
            }
            result => result,
        }
    }
    pub fn new(
        source: &str,
        eager: bool,
        policy: ValidationStringency,
        factory: Factory,
        asynchronous: bool,
    ) -> Result<Self> {
        Self::withInflaterFactory(
            source,
            eager,
            policy,
            factory,
            asynchronous,
            BlockGunzipper::getDefaultInflaterFactory(),
        )
    }
    pub fn withInflaterFactory(
        source: &str,
        eager: bool,
        policy: ValidationStringency,
        factory: Factory,
        asynchronous: bool,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        Self::withTransport(
            source,
            eager,
            policy,
            factory,
            asynchronous,
            inflater,
            Arc::new(NativeHttpTransport),
        )
    }
    pub fn withTransport(
        source: &str,
        eager: bool,
        policy: ValidationStringency,
        factory: Factory,
        asynchronous: bool,
        inflater: InflaterFactory,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self> {
        let response = HtsgetRequest::new(source)?
            .withDataClass(HtsgetClass::header)
            .getResponseWithTransport(transport.as_ref())?;
        let header = {
            let stream = response
                .intoDataStreamWithTransport(transport.clone())
                .map_err(HtsgetRequestError::from)?;
            let data = TicketInput::new(stream);
            let header = if asynchronous {
                read_header(
                    &mut <AsyncBlockCompressedInputStream as Blocks>::open(
                        data.clone(),
                        inflater,
                        false,
                    ),
                    policy,
                )?
            } else {
                read_header(
                    &mut <BlockCompressedInputStream<'static> as Blocks>::open(
                        data.clone(),
                        inflater,
                        false,
                    ),
                    policy,
                )?
            };
            data.close()?;
            header
        };
        let use_post = match HtsgetPOSTRequest::new(source)?
            .withDataClass(HtsgetClass::header)
            .getResponseWithTransport(transport.as_ref())
        {
            Ok(_) => true,
            Err(e) if e.className() == "htsjdk.samtools.util.RuntimeIOException" => false,
            Err(e) => return Err(e.into()),
        };
        let settings = Settings {
            endpoint: source.to_owned(),
            header: Arc::new(header),
            inflater,
            transport,
            options: RwLock::new(Options {
                eager,
                policy,
                factory,
                crc: false,
                origin: None,
            }),
        };
        Ok(Self {
            settings: Arc::new(settings),
            asynchronous,
            use_post,
            iterators: Vec::new(),
        })
    }
    pub fn r#type(&self) -> SamReaderType {
        SamReaderType::BAM_HTSGET_TYPE
    }
    pub fn isQueryable(&self) -> bool {
        true
    }
    pub fn hasIndex(&self) -> bool {
        false
    }
    pub fn getIndex(&self) -> Option<&dyn BAMIndex> {
        None
    }
    pub fn getFileHeader(&self) -> &SAMFileHeader {
        &self.settings.header
    }
    pub fn isUsingPOST(&self) -> bool {
        self.use_post
    }
    pub fn setUsingPOST(&mut self, use_post: bool) {
        self.use_post = use_post;
    }
    pub fn isAsynchronous(&self) -> bool {
        self.asynchronous
    }
    pub fn getValidationStringency(&self) -> ValidationStringency {
        self.settings.options.read().unwrap().policy
    }
    pub fn setValidationStringency(&mut self, policy: ValidationStringency) {
        self.settings.options.write().unwrap().policy = policy;
    }
    pub fn setSAMRecordFactory(&mut self, factory: Factory) {
        self.settings.options.write().unwrap().factory = factory;
    }
    pub fn setEagerDecode(&mut self, eager: bool) {
        self.settings.options.write().unwrap().eager = eager;
    }
    pub fn enableCrcChecking(&mut self, enabled: bool) {
        self.settings.options.write().unwrap().crc = enabled;
    }
    pub fn enableFileSource(&mut self, reader: Option<Source>, enabled: bool) {
        self.settings.options.write().unwrap().origin = if enabled { reader } else { None };
    }
    pub fn enableIndexCaching(&mut self, _: bool) -> Result<()> {
        Err(SamReaderError::Unsupported(Some(
            "Cannot enable index caching in HtsgetBAMFileReader",
        )))
    }
    pub fn enableIndexMemoryMapping(&mut self, _: bool) -> Result<()> {
        Err(SamReaderError::Unsupported(Some(
            "Cannot enable index memory mapping in HtsgetBAMFileReader",
        )))
    }
    pub fn getIteratorForSpan(&mut self, _: &BAMFileSpan) -> Result<SamReadIterator<'static>> {
        Err(SamReaderError::Unsupported(Some(
            "Cannot query htsget data source by file span",
        )))
    }
    pub fn getFilePointerSpanningReads(&self) -> Result<BAMFileSpan> {
        Err(SamReaderError::Unsupported(Some(
            "Cannot retrieve file pointers from htsget data source",
        )))
    }
    pub fn getIterator(&mut self) -> Result<SamReadIterator<'static>> {
        self.open(VecDeque::from([Task::Get(None, Filter::All)]), false)
    }
    pub fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> Result<SamReadIterator<'static>> {
        QueryInterval::assertIntervalsOptimized(intervals)
            .map_err(SamReaderError::illegal_argument)?;
        let mut named = Vec::with_capacity(intervals.len());
        for q in intervals {
            let seq = self.settings.header.getSequenceByIndex(q.referenceIndex)
                .ok_or_else(||SAMRecordError::NullPointer(
                    "Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceName()\" because the return value of \"htsjdk.samtools.SAMFileHeader.getSequence(int)\" is null".into()))?;
            named.push(Interval::new(seq.getSequenceName(), q.start, q.end));
        }
        self.queryIntervals(&named, contained)
    }
    pub fn querySequence(
        &mut self,
        sequence: &str,
        start: i32,
        end: i32,
        contained: bool,
    ) -> Result<SamReadIterator<'static>> {
        self.queryIntervals(
            &[Interval::new(
                sequence,
                start,
                if end == -1 { i32::MAX } else { end },
            )],
            contained,
        )
    }
    pub fn queryIntervals(
        &mut self,
        intervals: &[Interval],
        contained: bool,
    ) -> Result<SamReadIterator<'static>> {
        let tasks = if self.use_post && intervals.len() > 1 {
            VecDeque::from([Task::Post(
                HtsgetBAMQueryMultipleIntervalsIteratorFilter::new(intervals, contained),
            )])
        } else {
            intervals
                .iter()
                .enumerate()
                .map(|(index, i)| {
                    let previous = index.checked_sub(1).map(|j| intervals[j].clone());
                    Task::Get(
                        Some(i.clone()),
                        Filter::Single {
                            current: i.clone(),
                            previous,
                            contained,
                        },
                    )
                })
                .collect()
        };
        self.open(tasks, true)
    }
    pub fn queryAlignmentStart(
        &mut self,
        sequence: &str,
        start: i32,
    ) -> Result<SamReadIterator<'static>> {
        let reference = self.settings.header.getSequenceIndex(sequence);
        if reference == -1 {
            return self.open(VecDeque::new(), false);
        }
        let interval = Interval::new(sequence, start, start.wrapping_add(1));
        let filter = Filter::Start(BAMStartingAtIteratorFilter::new(reference, start));
        self.open(VecDeque::from([Task::Get(Some(interval), filter)]), true)
    }
    pub fn queryUnmapped(&mut self) -> Result<SamReadIterator<'static>> {
        let interval = Interval::fromLocatable(&**HtsgetRequest::UNMAPPED_UNPLACED_INTERVAL);
        self.open(
            VecDeque::from([Task::Get(Some(interval), Filter::All)]),
            true,
        )
    }
    fn open(&mut self, tasks: VecDeque<Task>, prefetch: bool) -> Result<SamReadIterator<'static>> {
        let iter: Box<dyn ActiveIterator> = if self.asynchronous {
            let iter =
                Records::<AsyncBlockCompressedInputStream>::new(self.settings.clone(), tasks)?;
            if prefetch {
                let source = iter.map(|item| {
                    item.map_err(|e| SAMRecordPrefetchError::source(e.className(), e.to_string()))
                });
                Box::new(Prefetch(SAMRecordPrefetchingIterator::fromFallible(
                    source,
                    Self::READAHEAD_LIMIT,
                )?))
            } else {
                Box::new(iter)
            }
        } else {
            Box::new(Records::<BlockCompressedInputStream<'static>>::new(
                self.settings.clone(),
                tasks,
            )?)
        };
        let active = Rc::new(RefCell::new(iter));
        self.iterators.retain(|w| w.strong_count() != 0);
        self.iterators.push(Rc::downgrade(&active));
        Ok(SamReadIterator::from_htsget(Tracked(active)))
    }
    pub fn close(&mut self) -> Result<()> {
        // A live GET chain can open its next interval after a close.
        // Subsequent reader closes must still reach that active stream.
        self.iterators.retain(|weak| weak.strong_count() != 0);
        for iter in self.iterators.iter().filter_map(Weak::upgrade) {
            iter.borrow_mut().try_close()?;
        }
        Ok(())
    }
}

fn read_header(stream: &mut impl Read, policy: ValidationStringency) -> Result<SAMFileHeader> {
    Ok(BAMFileReader::readHeader(
        &mut BinaryCodec::fromInputStream(stream),
        policy,
        None,
    )?)
}
fn contigs_match(interval: &Interval, record: &SAMRecord) -> bool {
    // Even a placed unmapped record has a null contig in SAMRecord, so
    // contigsMatch fails before querying any lazily decoded coordinates.
    let contig = record.getContig();
    contig.is_some() && interval.getContig() == contig
}
fn acceptUnmappedRecord(interval: &Interval, same_contig: bool, start: i32) -> bool {
    same_contig && CoordMath::encloses(interval.getStart(), interval.getEnd(), start, start)
}

fn acceptRecord<E>(
    interval: &Interval,
    same_contig: bool,
    start: i32,
    end: impl FnOnce() -> std::result::Result<i32, E>,
    contained: bool,
) -> std::result::Result<bool, E> {
    if !same_contig {
        return Ok(false);
    }
    let end = end()?;
    Ok(if contained {
        CoordMath::encloses(interval.getStart(), interval.getEnd(), start, end)
    } else {
        CoordMath::overlaps(interval.getStart(), interval.getEnd(), start, end)
    })
}

fn accepts_bam(interval: &Interval, record: &mut BAMRecord, contained: bool) -> Result<bool> {
    if record.encodingFields().getReadUnmappedFlag()
        && record.getAlignmentStart() != SAMRecord::NO_ALIGNMENT_START
    {
        return Ok(acceptUnmappedRecord(
            interval,
            contigs_match(interval, record.encodingFields()),
            record.getAlignmentStart(),
        ));
    }
    Ok(acceptRecord(
        interval,
        contigs_match(interval, record.encodingFields()),
        record.getAlignmentStart(),
        || record.getAlignmentEnd().map_err(BAMFileReaderError::from),
        contained,
    )?)
}

/// HtsgetBAMFileReader.BAMQueryMultipleIntervalsIteratorFilter. This is
/// distinct from the file-based BAM iterator filter of the same Java name.
pub struct HtsgetBAMQueryMultipleIntervalsIteratorFilter {
    intervals: Vec<Interval>,
    next: usize,
    current: Option<usize>,
    contained: bool,
}
impl HtsgetBAMQueryMultipleIntervalsIteratorFilter {
    pub fn new(intervals: &[Interval], contained: bool) -> Self {
        Self {
            intervals: intervals.to_vec(),
            next: 0,
            current: None,
            contained,
        }
    }
    /// The Java pair overload throws without a message. The shared
    /// SamRecordFilter trait has only a non-null message string.
    pub fn filterOutPair(&mut self, _: &SAMRecord, _: &SAMRecord) -> Result<bool> {
        Err(SamReaderError::Unsupported(None))
    }
    fn filter_using<E>(
        &mut self,
        mut accepted: impl FnMut(&Interval, bool) -> std::result::Result<bool, E>,
    ) -> std::result::Result<bool, E> {
        // HTSJDK checks hasNext before consulting its retained filter.
        // The final interval therefore accepts at most one record.
        while self.next < self.intervals.len() {
            let index = match self.current {
                Some(index) => index,
                None => {
                    self.current = Some(self.next);
                    self.next += 1;
                    self.next - 1
                }
            };
            if accepted(&self.intervals[index], self.contained)? {
                return Ok(false);
            }
            self.current = None;
        }
        Ok(true)
    }
}
impl SamRecordFilter for HtsgetBAMQueryMultipleIntervalsIteratorFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> std::result::Result<bool, SAMRecordError> {
        self.filter_using(|i, contained| {
            if record.getReadUnmappedFlag() && record.getStart() != SAMRecord::NO_ALIGNMENT_START {
                return Ok(acceptUnmappedRecord(
                    i,
                    contigs_match(i, record),
                    record.getStart(),
                ));
            }
            acceptRecord(
                i,
                contigs_match(i, record),
                record.getStart(),
                || record.getEnd(),
                contained,
            )
        })
    }
    fn filterOutPair(
        &mut self,
        _: &SAMRecord,
        _: &SAMRecord,
    ) -> std::result::Result<bool, SAMRecordError> {
        Err(SAMRecordError::UnsupportedOperation(String::new()))
    }
}

enum Filter {
    All,
    Start(BAMStartingAtIteratorFilter),
    Single {
        current: Interval,
        previous: Option<Interval>,
        contained: bool,
    },
    Multiple(HtsgetBAMQueryMultipleIntervalsIteratorFilter),
}
impl Filter {
    fn compare(&mut self, r: &mut BAMRecord) -> Result<FilteringIteratorState> {
        use FilteringIteratorState::*;
        let matched = match self {
            Self::All => true,
            Self::Start(filter) => {
                return Ok(filter
                    .compareToBAMFilter(r)
                    .map_err(BAMFileReaderError::from)?)
            }
            Self::Single {
                current,
                previous,
                contained,
            } => {
                accepts_bam(current, r, *contained)?
                    && match previous {
                        Some(i) => !accepts_bam(i, r, *contained)?,
                        None => true,
                    }
            }
            Self::Multiple(filter) => {
                !filter.filter_using(|i, contained| accepts_bam(i, r, contained))?
            }
        };
        Ok(if matched {
            MATCHES_FILTER
        } else {
            CONTINUE_ITERATION
        })
    }
}

enum Task {
    Get(Option<Interval>, Filter),
    Post(HtsgetBAMQueryMultipleIntervalsIteratorFilter),
}
impl Task {
    fn request(self, endpoint: &str) -> Result<(HtsgetHttpRequest, Filter)> {
        match self {
            Self::Get(interval, filter) => {
                let request = HtsgetRequest::new(endpoint)?
                    .withFormat(HtsgetFormat::BAM)
                    .withInterval(interval.as_ref().map(|i| i as &dyn Locatable))
                    .getConnection()?;
                Ok((request, filter))
            }
            Self::Post(filter) => {
                let request = HtsgetPOSTRequest::new(endpoint)?
                    .withFormat(HtsgetFormat::BAM)
                    .withIntervals(filter.intervals.iter().map(|i| Some(i as &dyn Locatable)))
                    .getConnection();
                Ok((request, Filter::Multiple(filter)))
            }
        }
    }
}

// The decompressor owns the reader. Keep access to its SequenceInputStream
// so an explicit close can advance through any still unopened data blocks.
type TicketBuffer = std::io::BufReader<HtsgetDataStream<'static>>;
#[derive(Clone)]
struct TicketInput(Arc<Mutex<Option<TicketBuffer>>>);
impl TicketInput {
    fn new(input: HtsgetDataStream<'static>) -> Self {
        Self(Arc::new(Mutex::new(Some(
            std::io::BufReader::with_capacity(128 * 1024, input),
        ))))
    }
    fn close(&self) -> Result<()> {
        // BufferedInputStream discards its compressed byte buffer before
        // invoking the underlying close, even when that call throws.
        let input = self.0.lock().unwrap().take();
        if let Some(mut reader) = input {
            reader.get_mut().close().map_err(HtsgetRequestError::from)?;
        }
        Ok(())
    }
}
impl Read for TicketInput {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut state = self.0.lock().unwrap();
        match state.as_mut() {
            Some(input) => input.read(buf),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "Stream closed",
            )),
        }
    }
}
trait Blocks: Read + Sized {
    fn open(stream: TicketInput, factory: InflaterFactory, crc: bool) -> Self;
}
impl Blocks for BlockCompressedInputStream<'static> {
    fn open(stream: TicketInput, factory: InflaterFactory, crc: bool) -> Self {
        let mut input = Self::withOptions(stream, false, factory);
        input.setCheckCrcs(crc);
        input
    }
}
impl Blocks for AsyncBlockCompressedInputStream {
    fn open(stream: TicketInput, factory: InflaterFactory, crc: bool) -> Self {
        let mut input = Self::withInflaterFactory(stream, factory);
        input.setCheckCrcs(crc);
        input
    }
}

/// The unfiltered stream keeps one decoded record ahead. FilteringSamIterator
/// wraps it in another PeekableIterator. Account for those reads before
/// applying filters, including validation errors from the lookahead.
struct Response<S> {
    stream: Option<S>,
    data: TicketInput,
    ordinal: i32,
    factory: Factory,
    lookahead: VecDeque<BAMRecord>,
    eof: bool,
    filter: Filter,
}
impl<S: Blocks> Response<S> {
    fn getRequestStream(
        settings: &Settings,
        request: HtsgetHttpRequest,
    ) -> Result<(S, TicketInput)> {
        let response = request.sendWithTransport(settings.transport.as_ref())?;
        if response.getFormat() != Some(HtsgetFormat::BAM) {
            return Err(SamReaderError::illegal_state(format!(
                "Expected format of response to be BAM but received + {}",
                response.getFormat().map_or("null", HtsgetFormat::name)
            )));
        }
        let input = response
            .intoDataStreamWithTransport(settings.transport.clone())
            .map_err(HtsgetRequestError::from)?;
        let crc = settings.options.read().unwrap().crc;
        let data = TicketInput::new(input);
        let mut stream = S::open(data.clone(), settings.inflater, crc);
        read_header(&mut stream, ValidationStringency::SILENT)?;
        Ok((stream, data))
    }
    fn close(&mut self) -> Result<()> {
        // If SequenceInputStream.close fails while retrieving a block,
        // Java leaves buffered bytes and the current record available.
        self.data.close()?;
        self.stream = None;
        Ok(())
    }
    fn new(settings: &Settings, filter: Filter, stream: S, data: TicketInput) -> Self {
        let factory = settings.options.read().unwrap().factory.clone();
        Self {
            stream: Some(stream),
            data,
            ordinal: 0,
            factory,
            lookahead: VecDeque::new(),
            eof: false,
            filter,
        }
    }
    fn getNextRecord(
        &mut self,
        settings: &Settings,
    ) -> Result<Option<(BAMRecord, ValidationStringency, bool)>> {
        let Some(stream) = self.stream.as_mut() else {
            return Ok(None);
        };
        let codec = BAMRecordCodec::withFactory(settings.header.clone(), self.factory.clone());
        let Some(mut record) = codec.decodeFrom(stream).map_err(BAMFileReaderError::from)? else {
            return Ok(None);
        };
        let options = settings.options.read().unwrap();
        if let Some(reader) = &options.origin {
            record.setFileSource(Arc::new(SAMFileSource::new(Some(reader.clone()), None)));
        }
        Ok(Some((record, options.policy, options.eager)))
    }
    fn decode(&mut self, settings: &Settings) -> Result<Option<BAMRecord>> {
        let Some((mut record, policy, eager)) = self.getNextRecord(settings)? else {
            return Ok(None);
        };
        self.ordinal = self.ordinal.wrapping_add(1);
        record.setValidationStringency(policy);
        if policy != ValidationStringency::SILENT {
            let strict = policy == ValidationStringency::STRICT;
            if let Some(errors) = record
                .asSAMRecord()
                .map_err(BAMFileReaderError::from)?
                .isValidFirstOnly(strict)?
            {
                for mut error in errors {
                    error.setRecordNumber(i64::from(self.ordinal));
                    if strict {
                        return Err(BAMFileReaderError::Format(format!(
                            "SAM validation error: {error}"
                        ))
                        .into());
                    }
                    eprintln!("Ignoring SAM validation error: {error}");
                }
            }
        }
        if eager {
            record.eagerDecode().map_err(BAMFileReaderError::from)?;
        }
        Ok(Some(record))
    }
    fn advance(&mut self, settings: &Settings) -> Result<Option<SAMRecord>> {
        let depth = match self.filter {
            Filter::All => 1,
            Filter::Start(_) => 2,
            _ => 3,
        };
        loop {
            while !self.eof && self.lookahead.len() < depth {
                match self.decode(settings)? {
                    Some(r) => self.lookahead.push_back(r),
                    None => self.eof = true,
                }
            }
            let Some(mut r) = self.lookahead.pop_front() else {
                return Ok(None);
            };
            match self.filter.compare(&mut r)? {
                FilteringIteratorState::MATCHES_FILTER => {
                    return Ok(Some(
                        r.intoReaderRecord().map_err(BAMFileReaderError::from)?,
                    ))
                }
                FilteringIteratorState::CONTINUE_ITERATION => continue,
                FilteringIteratorState::STOP_ITERATION => {
                    self.lookahead.clear();
                    self.eof = true;
                    return Ok(None);
                }
            }
        }
    }
}

struct Records<S> {
    settings: Arc<Settings>,
    tasks: VecDeque<Task>,
    current: Option<Response<S>>,
    accepted: VecDeque<SAMRecord>,
}
impl<S: Blocks> Records<S> {
    fn new(settings: Arc<Settings>, tasks: VecDeque<Task>) -> Result<Self> {
        let mut iter = Self {
            settings,
            tasks,
            current: None,
            accepted: VecDeque::new(),
        };
        iter.advance()?;
        Ok(iter)
    }
    fn advanceIterator(&mut self) -> Result<bool> {
        let Some(task) = self.tasks.pop_front() else {
            return Ok(false);
        };
        let (request, filter) = task.request(&self.settings.endpoint)?;
        let (stream, data) = match Response::<S>::getRequestStream(&self.settings, request) {
            Ok(pair) => pair,
            Err(e) => {
                self.failed_filter(filter);
                return Err(e);
            }
        };
        self.current = Some(Response::new(&self.settings, filter, stream, data));
        Ok(true)
    }
    fn failed_filter(&mut self, mut filter: Filter) {
        // Lazy.next() consumed the failed request, but Java increments
        // currentIntervalIndex only after the filtering iterator was built.
        for task in &mut self.tasks {
            if let Task::Get(_, next) = task {
                std::mem::swap(next, &mut filter);
            }
        }
    }
    fn advance(&mut self) -> Result<()> {
        loop {
            let opening = self.current.is_none();
            if opening && !self.advanceIterator()? {
                return Ok(());
            }
            let response = self.current.as_mut().unwrap();
            let chained = matches!(response.filter, Filter::Single { .. });
            let depth = if chained { 2 } else { 1 };
            while self.accepted.len() < depth {
                let next = match response.advance(&self.settings) {
                    Ok(v) => v,
                    Err(e) => {
                        if opening && self.accepted.is_empty() && chained {
                            let previous = self.current.take().unwrap();
                            self.failed_filter(previous.filter);
                        }
                        return Err(e);
                    }
                };
                let Some(record) = next else { break };
                self.accepted.push_back(record);
            }
            if !self.accepted.is_empty() || !chained {
                return Ok(());
            }
            response.close()?;
            self.current = None;
        }
    }
}
impl<S: Blocks> Iterator for Records<S> {
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        let record = self.accepted.pop_front()?;
        if let Err(e) = self.advance() {
            // Java replaces the current record only once advance succeeds.
            self.accepted.push_front(record);
            return Some(Err(e));
        }
        Some(Ok(record))
    }
}
impl<S: Blocks> ActiveIterator for Records<S> {
    fn try_close(&mut self) -> Result<()> {
        if let Some(response) = self.current.as_mut() {
            response.close()?;
        }
        Ok(())
    }
}
impl<S: Blocks> CloseableIterator for Records<S> {
    fn hasNext(&mut self) -> bool {
        !self.accepted.is_empty()
    }
    fn close(&mut self) {
        // Java closes only the active stream. Already decoded records
        // and lazy interval requests remain observable on subsequent next().
        let _ = self.try_close();
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        let msg = if self
            .current
            .as_ref()
            .is_some_and(|r| matches!(r.filter, Filter::Multiple(_)))
        {
            "Remove() not supported by FilteringSamIterator"
        } else {
            "remove"
        };
        Err(IteratorError::UnsupportedOperationException(Some(msg)))
    }
}

struct Prefetch(SAMRecordPrefetchingIterator);
impl Iterator for Prefetch {
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|r| r.map_err(Into::into))
    }
}
impl CloseableIterator for Prefetch {
    fn hasNext(&mut self) -> bool {
        SAMRecordPrefetchingIterator::hasNext(&self.0).unwrap_or(false)
    }
    fn close(&mut self) {
        self.0.close();
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        self.0.remove()
    }
}

impl ActiveIterator for Prefetch {
    fn try_close(&mut self) -> Result<()> {
        self.close();
        Ok(())
    }
}
pub(super) struct Tracked(Rc<Active>);
impl Tracked {
    pub(super) fn tryClose(&mut self) -> Result<()> {
        self.0.borrow_mut().try_close()
    }
}
impl Iterator for Tracked {
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.borrow_mut().next()
    }
}
impl CloseableIterator for Tracked {
    fn hasNext(&mut self) -> bool {
        self.0.borrow_mut().hasNext()
    }
    fn close(&mut self) {
        self.0.borrow_mut().close()
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        self.0.borrow_mut().remove()
    }
}
impl<'a> SamReaderIndexing<'a> for HtsgetBAMFileReader {
    fn getIndex(&mut self) -> Result<&mut (dyn BAMIndex + 'a)> {
        Err(SamReaderError::Unsupported(None))
    }
    fn hasBrowseableIndex(&mut self) -> Result<bool> {
        Ok(false)
    }
    fn getBrowseableIndex(&mut self) -> Result<&mut (dyn BAMReaderIndex<'a> + 'a)> {
        Err(SAMException::withMessage(
            "Cannot return index: index created by BAM is not browseable.",
        )
        .into())
    }
    fn iteratorForSpan(&mut self, span: &BAMFileSpan) -> Result<SamReadIterator<'_>> {
        Self::getIteratorForSpan(self, span)
    }
    fn getFilePointerSpanningReads(&self) -> Result<BAMFileSpan> {
        Self::getFilePointerSpanningReads(self)
    }
}
impl<'a> PrimitiveSamReader<'a> for HtsgetBAMFileReader {
    fn r#type(&mut self) -> Result<SamReaderType> {
        Ok(Self::r#type(self))
    }
    fn hasIndex(&self) -> bool {
        Self::hasIndex(self)
    }
    fn isQueryable(&self) -> bool {
        Self::isQueryable(self)
    }
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        Some(Self::getFileHeader(self))
    }
    fn getSharedFileHeader(&self) -> Option<Arc<SAMFileHeader>> {
        Some(self.settings.header.clone())
    }
    fn getIterator(&mut self) -> Result<SamReadIterator<'_>> {
        Self::getIterator(self)
    }
    fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> Result<SamReadIterator<'_>> {
        Self::query(self, intervals, contained)
    }
    fn queryAlignmentStart(&mut self, sequence: &str, start: i32) -> Result<SamReadIterator<'_>> {
        Self::queryAlignmentStart(self, sequence, start)
    }
    fn queryUnmapped(&mut self) -> Result<SamReadIterator<'_>> {
        Self::queryUnmapped(self)
    }
    fn close(&mut self) -> Result<()> {
        Self::close(self)
    }
    fn getValidationStringency(&self) -> ValidationStringency {
        Self::getValidationStringency(self)
    }
}
impl<'a> ReaderImplementation<'a> for HtsgetBAMFileReader {
    fn enableFileSource(&mut self, reader: Option<Source>, enabled: bool) {
        Self::enableFileSource(self, reader, enabled)
    }
    fn enableIndexCaching(&mut self, enabled: bool) -> Result<()> {
        Self::enableIndexCaching(self, enabled)
    }
    fn enableIndexMemoryMapping(&mut self, enabled: bool) -> Result<()> {
        Self::enableIndexMemoryMapping(self, enabled)
    }
    fn enableCrcChecking(&mut self, enabled: bool) {
        Self::enableCrcChecking(self, enabled)
    }
    fn setSAMRecordFactory(&mut self, factory: Factory) {
        Self::setSAMRecordFactory(self, factory)
    }
    fn setValidationStringency(&mut self, policy: ValidationStringency) {
        Self::setValidationStringency(self, policy)
    }
}
