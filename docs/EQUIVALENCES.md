# Equivalences

Where this library leaves the structure of HTSJDK, for speed or for memory, this file says why the
result is the same. The statements are written so that a formal proof can start from them. "Java"
means HTSJDK 5.0.0 on Temurin 17.

An entry has an identifier, `EQH-` and a name, which never changes. A comment `// Equivalence: ID`
stands before each Rust item that the entry is about. The parts of an entry are always the same:

- **Java.** The class and the methods with their lines, or `None` with the reason.
- **Rust.** The items that differ from the structure of these methods.
- **Compared with.** The other side of the equality: Java, or the ordinary path of this library. Then
  the number of processors and the validation stringency for which the claim holds.
- **Claim.** What is equal, for which inputs, and which state the claim is about.
- **Premises.** What must hold, and in brackets how that is ensured: by a `branch` that otherwise takes
  the ordinary path, by an `error`, by an `assert` (debug builds only), by a `type`, by the `code` of an
  item, by the `java` source, by another `entry`, by a `model` of the package `java-behavior`, by a
  `test`, or by runs of Java (`observed`). An `assumed` premise is ensured by nothing, and the limits say
  what happens without it.
- **Argument.** Why the claim follows.
- **Limits.** Where the equality ends, and what differs there.
- **Tests.** Tests of this repository that run both forms. **Evidence** names other comparisons.

If a change makes a premise false, change the code or the entry in the same commit. The paths of Java
files begin with the package.

## Threads

### EQH-POOL Results of the pool in the order of the jobs

**Java.** None. HTSJDK has no such pool.

**Rust.**
- `src/main/rust/htsjdk/samtools/util/Parallelism.rs`: `Ordered`, `submit`, `help`, `Slot::wait`, `Slot::run_ahead`, `reserve`

**Compared with.** A loop that runs each job when it is submitted. Processors: any. Stringency: any.

**Claim.** `Ordered::take` returns the results of the jobs in the order in which they were submitted, for
every number of threads. Every job whose result is taken runs exactly once. No call waits forever.

**Premises.**

1. A job owns its data. [type: Ordered::submit] It changes no shared state on which a result depends.
   [assumed: every caller of `Ordered::submit` keeps this rule]
2. A job waits for no result of the pool but those of jobs that it has submitted itself, and it ends if these waits
   end. [assumed: every caller of `Ordered::submit` keeps this rule]
3. A job uses no lock and no thread-local state that a thread can hold while it waits for a result.
   [assumed: every caller of `Ordered::submit` keeps this rule]

**Argument.** `submit` appends a slot to the stream and a job to the queue, and the job stores its result in
this slot. `take` removes the first slot and waits for it, so the order is that of the submissions,
whichever thread runs the jobs. A job leaves the queue under the lock of the pool, so it runs once.

`visit` holds the lock of a result while the caller looks at it. `is_ready` reads a flag that the job sets together
with its result, so the caller can ask it there. `len`, `is_empty` and `is_full` use no lock.

A thread that waits first looks at its slot. If there is no result, it runs the first job of the queue. If
the queue is empty, another thread is running the job of the slot. By 2 that job ends, and `wait_while`
looks at the slot again under its lock, so no signal is lost. If no thread can be started, the jobs stay
in the queue, and the waiting threads run all of them. An idle thread adds itself to a list under the
lock of the pool, and `submit` takes it off the list before it wakes it. So a wake-up before the thread
sleeps is not lost.

*Long jobs.* A thread that waits for a short job leaves the jobs of a stream from `Ordered::for_long_jobs` to others.
It takes the first job of the queue that is not of this kind, so it finds its own one also behind long ones. A thread
that waits for a long job takes the first job of the queue, and so do the threads of the pool. `submit` runs a long job
if the queue is full and has no other. Without such a stream each thread takes the same jobs in the same order as if
there were no such kind.

*Every wait ends.* A thread sleeps only if the lock of the pool has shown it that the queue has no job that it may take.
It may take the job that it waits for. So that job has a result, or another thread has begun it. Assume that threads
sleep forever. Each of them waits for a job that another one has begun. By 2 this job ends if the waits end that it, or a
job that its thread has begun later, has come to; so that thread sleeps forever, too. As the threads are finitely many, some
of them wait for each other in a circle. Look at the last job that each of them has begun, the one that sleeps. It
waits for a job that it has submitted itself, so that job has begun later than the sleeping one. The next thread has
begun its own last job at that moment or later. So round the circle each last job has begun later than the one before,
and also the first one later than itself. That is impossible. A thread outside the pool that sleeps in no job counts
as the start of a chain; nobody waits for it. Jobs that never stop coming do not matter either: before a thread takes
its own job, it takes at most those that were in the queue before.

*Long work ahead.* The jobs of a stream from `Ordered::for_long_work_ahead` start only while the queue is empty, and a
thread that waits for a job of another stream does not run them. If no stream is of this kind, the pool
takes the same jobs in the same order as if there were none. Such a job stays in its slot, and the pool
has only a reference to it in a second queue. `Slot::run_ahead` takes it out of the slot under a lock, so it runs once. No wait
for it can last forever:

- `Slot::wait` first runs the job of its own slot if nobody has taken it, whatever else is in the queues. So
  neither a missing thread nor other jobs that never stop coming can hold it up. If somebody has taken it,
  it is running, and it ends by 2. Until then the waiting thread does other jobs, one at a time, and looks at its slot after each.
- `submit` never waits for room for such a job. Both queues count for the limit of the pool. Beyond it
  the job stays in its slot only, for the thread that takes the result.
- If the stream is dropped, because the reader is closed or has failed, its slots go, and with them the
  jobs that nobody has taken. What is left of them in the queue does nothing.

`reserve` takes threads of the caller from the budget of the pool. This changes only how many threads run jobs, down to none, and
then the waiting threads run all of them.

If a job panics, the panic continues on the thread that takes the result.

**Limits.** The assumed premises are rules for the callers. A job that breaks the last two can wait forever. So can
a visitor that begins another visit of the same stream. The jobs of this library compress or decompress data that they
own. Each thread keeps an encoder that nobody else uses, and is reset for each job, and there is a common list of empty buffers. `visit` leaves out the result of a job that has panicked.

**Tests.** `results_keep_the_order_of_their_jobs`, `a_panic_reaches_the_thread_that_takes_the_result`,
`reserved_threads_are_missing_in_the_pool`, `a_visitor_can_ask_the_stream`, `streams_of_jobs_return_what_a_loop_returns`,
`who_waits_for_a_short_job_leaves_long_ones`, `a_short_job_finds_room_among_long_ones`,
`long_work_starts_when_no_other_job_waits`, `who_waits_for_a_short_job_does_no_long_work`,
`who_waits_for_long_work_does_it`, `a_job_can_wait_for_long_work_of_its_own`, `long_work_ends_with_its_stream`,
`long_work_counts_for_the_limit_of_the_queue`, `a_panic_in_long_work_comes_with_its_result`,
`long_work_is_done_while_other_jobs_never_stop`, `every_wait_ends`

**Evidence.** 2.5 million jobs of up to 40 streams on 1 to 32 threads, with panics, with streams that were
dropped, and in processes that may not start a thread.

### EQH-BGZF-POOL Compressed blocks from the pool

**Java.**
- `htsjdk/samtools/util/BlockCompressedOutputStream.java`: `BlockCompressedOutputStream.write:292-305`,
  `BlockCompressedOutputStream.deflateBlock:383-421`, `BlockCompressedOutputStream.writeGzipBlock:427-450`,
  `BlockCompressedOutputStream.flush:320-325`, `BlockCompressedOutputStream.close:337-361`,
  `BlockCompressedOutputStream.getFilePointer:367-369`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/BlockCompressedOutputStream.rs`: `compress`, `Finished`,
  `BlockCompressedOutputStream::deflate_block`, `BlockCompressedOutputStream::write_ahead`,
  `BlockCompressedOutputStream::settle`, `BlockCompressedOutputStream::gains_from_pool`,
  `BlockCompressedOutputStream::getFilePointer`

**Compared with.** The same stream on one thread. Processors: any. Stringency: any.

**Claim.** For every sequence of calls and every number of threads, the destination, the GZI index and an MD5
digest behind the stream receive the same sequence of `write` calls, and `getFilePointer` returns the
same values until a write fails. After a failure of the input, of the program or of the destination,
the destination holds the same bytes, and the same error is reported.

**Premises.**

1. Results come in the order of the jobs. [entry: EQH-POOL]
2. The member of a block depends on the data of the block and on the compression level only. [code: compress]
   With the feature `scoped-bgzf` it depends on the encoder of the stream too.
   [assumed: the result of that encoder depends on its arguments alone]
3. A writer that is not closed is dropped. [assumed: the program returns its error instead of leaking the writer]
4. Before the program reports an error of its own about a record, it calls `settle`. The BAM and the VCF
   writer do so. [code: BAMOutput::encoding_error, IndexingVariantContextWriter::settle]
5. Nobody else writes to the destination. [assumed: a program that has two writers for one file calls
   `settle` of `SAMFileWriter` or `VariantContextWriter` after each record]

**Argument.** The pool is used after eight blocks, for a level other than 0, if the path names a regular file
or a pipe. The calling thread cuts the blocks with the same rule in both ways, because `append` calls
`deflate_block` when the buffer is full in both. `compress` resets the deflater for each block. Only
the calling thread writes. It takes the members in order and passes them to `write_block`, which is
also what happens without the pool. So the sequences of calls are equal if each block is written in the
end. `flush` and `close` write all submitted blocks, and so does the destructor.

A failed write stops the sequence at the same byte in both ways, because nothing but the writes themselves
changes the destination. `block_len` stays set after a failure, and then the destructor writes nothing.
`settle` returns a failure only if a byte has followed the block, which is when a single thread would
have reported it. If a job panics, `lost` stays set, and the stream accepts and writes nothing more.

**Limits.**

- A failed write is noticed up to two blocks per thread later than on one thread. The program can do more
  until then, for example read on. If its input fails within these blocks, after the destination has
  failed, it reports the input. The first case also holds for a reader that closes a pipe.
- A failed write of a block that no byte has followed is reported by the next call, with and without the
  pool. HTSJDK reports it in the call that fills the block.
- The compressed bytes are those of libdeflate and not those of HTSJDK's deflaters.
- If the program leaks a writer, the last blocks are missing. On one thread it would be at most one.

**Tests.** `the_pool_does_not_change_what_is_written`, `a_stream_with_the_pool_writes_like_one_without`,
`a_settled_vcf_writer_has_written_all_full_blocks`

**Evidence.** 396 random scripts of writes, flushes and queries, with 3.9 million `write` calls; 2,376 sinks that
fail at a chosen byte; 1,074 limits of the file size for BAM and VCF files.

### EQH-INDEX-MARKS Index positions that count blocks

**Java.**
- `htsjdk/samtools/BAMFileWriter.java`: `BAMFileWriter.writeAlignment:134-152`
- `htsjdk/samtools/BAMIndexer.java`: `BAMIndexer.processAlignment:126-137`, `BAMIndexBuilder.processAlignment:225-267`
- `htsjdk/samtools/BinningIndexBuilder.java`: `BinningIndexBuilder.processFeature:93-146`,
  `BinningIndexBuilder.generateIndexContent:152-182`
- `htsjdk/variant/variantcontext/writer/IndexingVariantContextWriter.java`: `IndexingVariantContextWriter.add:217-220`
- `htsjdk/tribble/index/tabix/TabixIndexCreator.java`: `TabixIndexCreator.addFeature:72-96`,
  `TabixIndexCreator.finalizeFeature:98-106`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/BlockCompressedOutputStream.rs`: `MARK_STEP`, `Marks`,
  `BlockCompressedOutputStream::count_marks`, `BlockCompressedOutputStream::mark`,
  `BlockCompressedOutputStream::resolve`, `BlockCompressedOutputStream::blocks_begun`
- `src/main/rust/htsjdk/samtools/BAMFileWriter.rs`: `BAMOutput::index_record`, `BAMOutput::relocate_index`,
  `BAMOutput::witness`, `BAMOutput::write_error`
- `src/main/rust/htsjdk/tribble/index/tabix/TabixIndexCreator.rs`: `TabixIndexCreator::addFeatureAt`,
  `PendingFeatures::relocate`

**Compared with.** An indexer that gets the file pointer of each record. Processors: any. Stringency: any.

**Claim.** The `.bai` or `.tbi` file has the bytes that it has if the indexer gets the file pointers, also
if the program fails. Errors come at the same record with the same text.

**Premises.**

1. A mark is a file pointer in which the address of the block is replaced by `a + 2 * n`. Here `a` is the
   address of the block at the last `count_marks`, and `n` is the number of blocks since then.
   [code: BlockCompressedOutputStream::mark]
2. A block of the file has at least 28 bytes: a header of 18 bytes, a footer of 8 and at least 2 of deflated
   data. [code: compress]
3. The index builders do three things with a pointer: they store it, compare it with another one, and ask
   whether two lie in the same or in adjacent blocks.
   [code: BAMIndexer, BinningIndexBuilder, Bin, BAMIndexMetaData, TabixIndexCreator]
4. Each stored value is resolved once between two calls of `count_marks`, or not at all. A pointer from
   before the last `count_marks` has an address of at most `a`, so it is its own mark, and `resolve` does not
   change it. [code: BAMOutput::index_record, PendingFeatures::relocate]

**Argument.** Blocks have increasing addresses and increasing numbers, and the offset in the block is the same,
so two marks compare like their pointers. The question for the same or an adjacent block asks whether the
addresses differ by 0 or 1. By 1 and 2 they differ by 0 exactly for the same block, and by 1 never, for
marks as for pointers. By induction over the records, the state of the indexer with marks is its state
with pointers, with each pointer replaced by its mark. `relocate` undoes this. The special values -1 and 0
are kept: -1 is below every mark, and 0 is the start of the file, which no mark after `a` replaces.

Marks of two files cannot be compared. If a `VariantContextWriterBuilder` gives one creator to several
writers, as HTSJDK does, the creator gets the file pointers and no marks.

The BAM indexer writes a reference when a record of a later one arrives, and at the end. Before that,
`settle` writes all earlier blocks. Hence their addresses are known, and if one of them cannot be
written, the reference is not written either, as in Java. Then the marks start anew. The Tabix creator
writes at the end only. The texts of its two errors with pointers are made after `resolve`.

If a write fails, the message without the pool names the record with the first byte behind the block.
`witness` keeps the text of this record for each block that is not written yet.

**Limits.**

- HTSJDK names the record with the last byte of the block. That is another one only if a record ends
  exactly where the block ends.
- The addresses of the blocks take 8 bytes each, in a BAM file until the next reference, in a `.vcf.gz`
  file until the end.
- A caller that asks for the file pointers of each record waits for the blocks. This concerns writers with
  a progress logger and `addAlignmentMut`.

**Tests.** `the_pool_does_not_change_what_is_written`, `a_stream_with_the_pool_writes_like_one_without`

**Evidence.** Indexes of files with 1 to 30,000 references and with records of up to 200,000 bases; messages for
full disks.

### EQH-SPILL-POOL Files of a sort through the pool

**Java.**
- `htsjdk/samtools/util/SortingCollection.java`: `SortingCollection.spillToDisk:250-276`,
  `FileRecordIterator.advance:647-649`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/SortingCollection.rs`: `Spill::write_with`, `write_in_pool`, `ReadAhead`, `Chunk`,
  `Run::open`, `SortingCollection::encode_in_pool`
- `src/main/rust/htsjdk/samtools/BAMRecordCodec.rs`: `BAMRecordCodec::encode_ahead`
- `src/main/rust/htsjdk/samtools/util/SnappyLoaderInternal.rs`: `Blocks`, `SnappyOutputStream::use_pool`,
  `SnappyOutputStream::take_chunks`, `SnappyOutputStream::settle`, `SnappyOutputStream::leave_pool`

**Compared with.** The same collection on one thread. Processors: any. Stringency: any.

**Claim.** For every number of threads, the runs have the same records in the same order, their files get the
same `write` calls, and the merged sequence is the same. A full temporary directory fails the same call of
the collection with the same message.

**Premises.**

1. Results come in the order of the jobs. [entry: EQH-POOL]
2. A chunk of the Snappy stream depends on the 32,768 bytes of its block only. [code: compress]
3. The order within a run does not depend on the number of threads. [entry: EQH-EQUAL-RECORDS]
4. The bytes that `BAMRecordCodec` writes for a record depend on the record only. It has one other effect: unless the reader is
   SILENT, it warns at the first record on a reference of more than 512 Mbp. It changes a copy of the record if the CIGAR has more
   than 65,535 operators. [code: BAMRecordCodec::write_borrowed, BAMRecordCodec::writeFixed]
5. Several threads may read a record. Some errors of its tags and of its CIGAR are reported only by the first call that meets them,
   with LENIENT as a message. `encode_ahead` leaves a record with such an error in store to its turn, and the question for it
   changes nothing. [type: SAMRecord] [branch: BAMRecordCodec::encode_ahead, SAMRecord::hasPendingError]
6. Any other function that `encode_in_pool` gets appends for a record what the codec writes for it, or fails like the codec, and
   does nothing else. If it returns false, it has done nothing at all. [assumed: the caller has to pass such a function]

**Argument.** The calling thread encodes the records and cuts the blocks. It passes the chunks on in order, and
`make_room` decides as without the pool when the collected chunks are written. Before the last record,
`leave_pool` takes all chunks and compresses the other full blocks. The stream is then in the state that it
has without the pool, and a write that failed is reported to the codec, as before. If encoding a record
fails, `settle` reports a write that failed before.

With `write_in_pool`, for runs of at least 8,192 records, each job encodes consecutive records of the run into one buffer, and the
calling thread writes the buffers in order. By premises 4 and 6, the stream gets the bytes that the codec writes. `encode_ahead`
leaves the records with another effect to the calling thread, which encodes them at their place in the order. So the messages come
in this order, and none comes from a record behind the first failure. Each record is encoded once. If this fails, the job ends,
and returns the bytes of the records before it and the error. The calling thread writes these bytes and then reports the error, so
a write that fails before has precedence. Jobs may have encoded later records by then. By 5 that has no effect. If a buffer cannot
be written, the codec meets the failure with the last record of the run, which no job has touched, and adds its text. The records
are dropped after the run is complete.

For the merge, `ReadAhead` gives the bytes of the file in order. It keeps an error until the bytes before it
have been read. The records are decoded and compared by the calling thread, as without the pool.

**Limits.** With the pool, the merge holds two more chunks for each run, together at most 64 MiB. More than
1,024 runs are therefore read without it. A failed write is noticed up to two chunks per thread later, so the
warning about a long reference can still appear if its first record is in these chunks. If a codec fails for a record after a
write has failed, the message of the write lacks the text that the codec adds.

**Tests.** `the_pool_does_not_change_a_spill_file_or_what_is_read_from_it`,
`a_run_that_the_pool_encodes_has_the_same_bytes_and_the_same_error`, `a_collection_returns_its_runs_in_order`,
`an_encoder_ahead_leaves_errors_and_messages`, `messages_of_a_sort_do_not_depend_on_threads`

**Evidence.** Sorts with runs of 5,000 records, and with full temporary directories; runs of 20,000 records with long references,
long CIGARs, damaged CIGARs and tags and names that are too long, at both ends and inside of a run, and with 23 limits of the
file size.

## Sorting

### EQH-SORTED-RUNS Runs and their merge

**Java.**
- `htsjdk/samtools/util/SortingCollection.java`: `SortingCollection.add:170-202`, `SortingCollection.doneAdding:209-229`,
  `SortingCollection.spillToDisk:250-276`, `SortingCollection.iterator:292-304`, `MergingIterator.<init>:522-535`,
  `MergingIterator.next:576-590`, `PeekFileRecordIteratorComparator.compare:671-675`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/SortingCollection.rs`: `SortingCollection`, `SortingCollection::spillToDisk`,
  `SortingCollection::parallel_stable_runs`, `SortingCollection::retain_in_memory`,
  `SortingCollection::try_replay_ordered_runs`, `Merge`, `Merge::less`, `Merge::enter_empty`, `Merged`, `ByHead`
- `src/main/rust/htsjdk/samtools/BAMRecordCodec.rs`: `BAMRecordCodec::decode_spill`

**Compared with.** Java. Processors: the same number on both sides. Stringency: any.

**Claim.**

- (a) A run is a stretch of consecutive additions, sorted by the comparator. It ends when the limit is reached or `spillToDisk` is
  called, which is allowed at any time before the iteration begins.
- (b) The iterator returns the merge of the runs. If two records compare equal, that of the earlier run comes first.
- (c) For the same runs, the sequence is that of Java.
- (d) A record that was written to a file comes back as `decode(encode(record))`, any other one as itself. The name,
  CIGAR, bases, qualities and tags of an alignment record come back encoded, as in Java. If one of them is damaged, the
  first caller that reads it gets the error. Nobody does if the record is only written to a BAM file, except for the
  CIGAR, which the encoder reads.
- (e) Each call of `iterator` returns all records. If none was written to a file, it sorts them again, from the order that the call
  before has left. With `setDestructiveIteration(true)`, the default, this needs that no record has been taken.

**Premises.**

1. The comparator is a total preorder. [assumed: the caller has to pass such a comparator] With `withJava17RunSort` and
   `newFallible` this is needed only for the records of runs that a projection has ordered, all of them together. With
   `withJava17RunSortIf` and `withJava17KeySortIf` it is needed for all records together for which `suspect` is false.
2. Within a run, records that compare equal have the order of Java. [entry: EQH-EQUAL-RECORDS]
3. `java_behavior::sorted_collections` makes the comparisons of a `TreeSet`, for any comparator, and has its result.
   [model: sorted_collections]
4. A caller of `try_replay_ordered_runs` starts it only if no record of a run is less than one of an earlier run.
   [assumed: the encoder has seen all records in the order of the files]

**Argument.** `add` ends a run at the same count as Java, and `doneAdding` writes the last one only if there are others. `Merge`
keeps the first record of each run in a heap, and `Merge::less` orders the heap by the comparator and then by the number of the run.
Java keeps them in a `TreeSet` with the same order. By 1 this order is total and strict, so the least element is the same in both,
whatever the structure.

By (d) a comparator can fail on a record from a file, so the comparisons matter as well as the order. A `TreeSet` compares an
element that enters it while it is empty with itself. In `MergingIterator` these are the first record of the first run, when the
iterator is made, and each further record of the last run, once the others are used up. `Merge::enter_empty` makes the same
comparisons in the same calls.

If `checked_order` has sorted a run, the comparator may contradict itself, and the sequence depends on the comparisons that are
made. `Merged::Tree` then does what `MergingIterator` does: it adds the runs to the model of a `TreeSet` in their order, takes the
first one out, reads its next record and adds it again. `ByHead` is `PeekFileRecordIteratorComparator`.

`try_replay_ordered_runs` gives the files to the caller one after another. By 4 and (b) this is the merged sequence. It declines,
and has no effect, before the last addition, if the iteration has begun, and if `checked_order` has sorted a run.

`retain_in_memory` leaves out records before the sort if nothing has been written, and keeps the order of the others.
`parallel_stable_runs` sorts each run stably on every number of processors.

For (e), the constructor of Java's `InMemoryIterator` sorts the array in place, and `iterator` here calls `sort` on the same
records. By 2 a second sort can move equal records again, in the same way on both sides. Files are opened anew.

**Limits.**

- If the comparator is not a preorder and the collection was not told so by `withJava17RunSort`, its two forms with `suspect` or
  `newFallible`, the sequence can be another one than in Java, Java can throw an exception, and here the sort can panic.
- With `parallel_stable_runs` the order of equal records is not Java's on three or more processors.
- Two records of different runs that tie in what the comparator reads first are compared in both, but the heap can do so
  some records later than the `TreeSet`, or with the two in the other order. If the comparator fails on one of them, more
  records can have been written before the exception. If it can fail on both, the exception can be that of the other one.
- If a read name is damaged, the comparators fail as in Java, but with a `NullPointerException` where Java has a
  `StringIndexOutOfBoundsException`.
- After a record has been taken from a destructive iterator over records in memory, `iterator` returns an `IllegalStateException`.
  Java has replaced the record by null and passes it to the comparator, which mostly ends in a `NullPointerException`. A single
  record is not compared, and Java returns null for it.

**Tests.** `the_pool_does_not_change_a_spill_file_or_what_is_read_from_it`, `equal_records_are_ordered_like_equal_keys`,
`a_collection_returns_its_runs_in_order`, `a_comparator_that_contradicts_itself_has_the_order_of_java`,
`runs_can_be_replayed_in_the_order_of_their_creation`,
`a_record_that_enters_an_empty_tree_is_compared_with_itself`,
`a_merge_compares_a_record_with_itself_when_a_tree_set_does`, `a_sort_by_name_fails_on_damaged_tags_that_the_comparator_reads`

### EQH-EQUAL-RECORDS Order of equal records

**Java.**
- `htsjdk/samtools/util/SortingCollection.java`: `SortingCollection.spillToDisk:250-276`, `InMemoryIterator.<init>:469-475`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/SortingCollection.rs`: `java_order`, `reorders_equal_records`,
  `projected_order`, `checked_order`, `SortingCollection::sorted_sources`, `SortingCollection::codec_order`,
  `SortingCollection::sort_runs_by_key`, `SortingCollection::withJava17RunSortIf`,
  `SortingCollection::withJava17KeySortIf`, `SortingCollection::newFallible`
- `src/main/rust/htsjdk/samtools/util/Parallelism.rs`: `java_processors`

**Compared with.** Java. Processors: the same number on both sides. Stringency: any.

**Claim.** Records of a run that compare equal have the order that `Arrays.parallelSort` gives them on the same
number of processors. This order is a function of the records and of the number of processors. It does not
depend on the number of threads. A run of at most 8,192 records keeps the order of the additions, and so
does every run on one or two processors.

**Premises.**

1. The comparator is a total preorder. [assumed: the caller has to pass such a comparator] `checked_order` needs
   only that its answers do not depend on the time of the call. With `withJava17RunSortIf` and `withJava17KeySortIf`
   the comparator has to be a preorder for all records together for which `suspect` is false.
2. `java_processors()` is what `Runtime.availableProcessors()` returns for the same process: the number of
   processors in the affinity mask, or the quota of its own control group, rounded up, if that is less.
   [observed: 19 runs of Temurin 17 with masks, quotas, periods, weights and nested groups]
   [test: processors_are_counted_like_in_java]
3. `java_behavior::parallel_sort` gives the order and the failures of `Arrays.parallelSort` for a given
   parallelism of the common pool, which is one less than the number of processors and at least 1. For at
   most 8,192 records or a parallelism of 1 that is a stable sort. [model: parallel_sort]
4. The keys that `sort_runs_by_key` gets for the records of a run compare like the records, and are equal exactly if the
   records compare equal. [assumed: the caller has to pass such keys]
5. The comparator of `withJava17KeySortIf` gives for two keys what that of the collection gives for their records.
   [assumed: the caller has to pass such a comparator]
6. A caller of `newFallible` looks at `failure` after each call that sorts or merges, and ends with what it finds there.
   [assumed: the comparator answers 0 after a failure, so that the order means nothing any more]
7. The permutation that `SortingCollectionCodec::spillOrder` returns is that of a stable sort by the comparator of the collection.
   [assumed: the codec has to know this comparator] Each record occurs in it once. [branch: SortingCollection::codec_order]

**Argument.** Two sorts by the same preorder can only differ in the order of equal records. `java_order` gets the
records after a stable sort. For a short run or one or two processors this is Java's order. Otherwise it gives
equal records the same rank. If all ranks differ, there is only one order. If not, the model sorts the ranks
in the order of the additions. By premise 1 they compare like the records, so the model makes the same
decisions as for the records. The number of threads only divides the work of the stable sort.

`sort_runs_by_key` sorts the keys stably, each with the place of its record, and gives them to `java_order`. By
premise 4 this is the order that the comparator gives. If one record of a run has no key, the comparator sorts the
run. It also merges the runs, so all keys together need not be comparable.

`codec_order` gives the permutation of premise 7 to `java_order`, with the comparator to tell which neighbours are equal. That is
what `projected_order` does with a permutation of its own. A collection that sorts by keys, by a projection or with `checked_order`
does not ask the codec.

`checked_order` passes the comparator itself to the model, so it needs no preorder. The query name order of
paired records that are both first and second of the pair, or neither, contradicts itself. The keys of the BAM writer
are not used for them, and `checked_order` sorts their run. With `withJava17RunSortIf` it sorts the runs that hold a record
for which `suspect` is true. In all others the comparator is a preorder by 1. `withJava17KeySortIf` does the same with keys that
threads can share, and by 5 the model gets the same answers from them.

`newFallible` is for a comparator that throws in Java. Here it returns the error, and the model of premise 3 ends with it.
A run of at most 8,192 records, and any run on one or two processors, is one sort in both. Then the first comparison that
fails is the same, and so is the error. A longer run is sorted in parts. If several of them fail, `failure` gets the error of
the first part, whatever the number of threads. A run whose sort has failed is not written, and the runs before it are not
opened, as in Java, where the exception leaves `spillToDisk` and `iterator`. In all other respects the collection is one with
`withJava17RunSort`.

**Limits.**

- If a comparator breaks its contract or throws, Java's parallel sort may not end. `checked_order` then returns an order or
  an error, and `newFallible` reports the error. It can come from another comparison than that of a sort in one piece, for example
  if a part begins with two records that both make the comparator fail.
- A quota in version 1 of control groups is not seen, and `-XX:ActiveProcessorCount` has no counterpart.
- `allowed()`, which limits the threads, is another number: it rounds a quota down and follows the groups
  above as well.

**Tests.** `equal_records_are_ordered_like_equal_keys`, `keys_sort_a_run_like_the_comparator`,
`an_order_of_the_codec_leaves_equal_records_where_the_comparator_does`,
`processors_are_counted_like_in_java`, `equal_records_have_one_order_for_any_number_of_threads`,
`a_collection_returns_its_runs_in_order`, `a_comparator_that_contradicts_itself_has_the_order_of_java`,
`a_run_without_a_suspect_record_needs_no_checked_sort`, `the_first_part_of_a_run_decides_which_failure_is_reported`,
`a_run_whose_sort_failed_is_not_written`, `runs_are_not_opened_if_the_last_sort_failed`

**Evidence.** Eight programs that sort BAM, VCF, GFF and BED data, against Java on 1, 2, 3, 4, 8 and 16 processors,
by affinity and by `-XX:ActiveProcessorCount`, and one with quotas of 150 to 350%.

### EQH-SORT-KEYS Sort keys of records

**Java.**
- `htsjdk/samtools/SAMRecordCoordinateComparator.java`: `SAMRecordCoordinateComparator.compare:47-70`,
  `SAMRecordCoordinateComparator.fileOrderCompare:87-105`
- `htsjdk/samtools/SAMRecordQueryNameComparator.java`: `SAMRecordQueryNameComparator.compare:35-70`

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMFileWriterImpl.rs`: `Sorter::coordinate_key`, `Sorter::coordinate_tie`, `Sorter::sort_keys`,
  `Sorter::mate_coordinate_keys`, `Sorter::query_order`

**Compared with.** The order of the run that the comparator gives. Processors: the same number on both sides. Stringency: any.

**Claim.** Each function returns the order of the ordinary path, equal records included, or `None`. Then the run is sorted with the
comparator, which reports its errors. None of the functions has used up an error that a record reports only once.

**Premises.**

1. For coordinate order each record has a header, a name of ASCII, a start that is not negative, and references that can be looked
   up. [branch: Sorter::coordinate_key]
2. For query-name order each record has a name of ASCII, and a paired one is either first or second of its pair.
   [branch: Sorter::query_order]
3. Two sorts of keys that compare alike give equal keys the same order. [entry: EQH-EQUAL-RECORDS]
4. HI is read only from a record whose tags can be decoded and have no CG that must still become the CIGAR.
   [branch: Sorter::query_order, SAMRecord::hasPendingTagError]

**Argument.** The first key of a coordinate is reference, start and strand in one number. Java puts records without a reference last
and does not compare their start. Their key has the largest reference and the start 0. Starts and references are not negative, so
Java's subtractions do not overflow. Name, flags, mapping quality, mate and insert size follow in Java's order. For ASCII the order
of the bytes is that of the strings. A leaf of the sort whose positions already ascend is sorted position by position, stably, which
gives the same leaf.

For names, the number for the pair puts first before second before unpaired. Forward comes before reverse, primary before secondary,
and other records before supplementary ones. HI is read only for a tie, and a record without it comes first. If a tag HI is not an
integer, the function returns `None`, and the comparator meets the same error again. The error of tags that cannot be decoded comes
only once, so by 4 it is left to the comparator. With `compact`, twelve bytes of the name behind the common start are compared
first. The padding with zeros can only make two names equal that differ, and then the full keys are compared.

**Limits.** With fewer than 128 records the comparator is always used.

**Tests.** `records_are_sorted_like_by_their_comparators`, `long_runs_are_sorted_like_by_the_coordinate_comparator`,
`long_runs_are_sorted_like_by_the_name_comparator`, `a_sort_by_name_fails_on_damaged_tags_that_the_comparator_reads`

**Evidence.** Sorted files against Java and against the comparator alone, as for EQH-EQUAL-RECORDS.

### EQH-WRITER-ORDER Header and order of written records

**Java.**
- `htsjdk/samtools/SAMFileWriterImpl.java`: `SAMFileWriterImpl.addAlignment:194-204`
- `htsjdk/samtools/SAMRecord.java`: `SAMRecord.setHeaderStrict:1801-1817`
- `htsjdk/samtools/SAMSortOrderChecker.java`: `SAMSortOrderChecker.isSorted:44-54`

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMFileWriterImpl.rs`: `SAMFileWriterImpl::bind_alignment`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::bind_writer_header`

**Compared with.** `setHeaderStrict` and `isSorted`, which are Java's methods. Processors: any. Stringency: any.

**Claim.** `bind_alignment` gives the record the same header and reference indices, or fails with the same error and leaves the record as it
was. It accepts the same order of records.

**Premises.**

1. The remembered name and index come from a look-up in the dictionary that the writer has now, and the index is not -1.
   [code: SAMRecord::bind_writer_header, SAMFileWriterImpl::install]
2. The remembered position is that of the record before. [branch: SAMFileWriterImpl::bind_alignment]
3. A program does not move a record after it has written it. [assumed: the callers are expected to keep to that]

**Argument.** By 1 a record with the remembered name gets the index that the look-up would give, and its mate as well if it shares
the name. Both names are resolved before either index is set. For coordinate order `fileOrderCompare` uses only the header, the
reference and the start, and the header is set. So the position is enough. The position replaces the one before even if
the order is wrong, as in Java. Therefore both keys in the message are those of the present record.

**Limits.** Java keeps a reference to the record before. If premise 3 is false, Java compares with the moved record.

**Tests.** `the_cached_lookup_and_position_agree_with_the_checker`

## Reading and writing BAM records

### EQH-BLOCKS-AHEAD BGZF members read ahead

**Java.**
- `htsjdk/samtools/util/BlockCompressedInputStream.java`: `BlockCompressedInputStream.processNextBlock:510-546`,
  `BlockCompressedInputStream.inflateBlock:548-562`, `BlockCompressedInputStream.seek:361-394`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/BlockCompressedInputStream.rs`: `ReadAhead`, `State::inflate_ahead`,
  `State::process_next_block`, `State::stop_reading_ahead`, `BlockCompressedInputStream::seek_with_cache`,
  `BlockCompressedInputStream::start_inflate`

**Compared with.** The same stream without reading ahead. Processors: any. Stringency: any.

**Claim.** During the scan of a whole BAM file, the threads of the pool inflate members before the consumer asks for them.
For every sequence of reads and seeks, the consumer gets the bytes, the virtual offsets and the errors that it gets without
reading ahead, each at the same request.

**Premises.**

1. The input is a regular file that was opened by its name. [branch: BAMFileIterator::new, BlockCompressedInputStream::start_inflate]
2. The file does not change while it is open. [assumed: another program could write to it]
3. Results come in the order of the jobs. [entry: EQH-POOL]
4. If a job inflates a member to exactly its ISIZE with libdeflate, the ordinary decoder returns the same bytes.
   `inflate_ahead` leaves out the members for which the Intel inflater is stricter, and all if the
   inflater is a custom one. CRC checking requires an exact match with the footer in the validation scan
   (EQH-VALIDATION-BATCHES) and otherwise disables the pool. [branch: State::inflate_ahead] [test: reading_ahead_changes_nothing]

**Argument.** Only the calling thread reads the file, one member after the other. The members between `consumed` and the cursor
are those of `jobs`, followed by `next`. The consumer takes them in this order, and a new member is read only behind them. So
it gets member `k` at the request at which it would have been read.

- A member goes to `jobs` only if its framing is complete and usual and it has 1 to 65,536 bytes. Anything else, such as the
  end of the file, an error or an empty member, becomes `next`, and nothing behind it is read until the consumer has taken it.
  So an error at `k` is seen at the request for `k`, and the request after it continues where it would have continued.
- If a job does not give exactly the stated size, the ordinary decoder gets the same compressed bytes when the turn of the
  member comes. The current block is then the one before it, whose array matters for a member with an overstated size.
- A seek to another member sets the cursor. A seek within the current one leaves the cursor in Java where it is, which is
  `consumed`. Both forget what was read ahead.

**Limits.** The cursor of the file is ahead of the consumer, which only another user of the same open file could see. A stream
holds at most two members for each thread, and all streams together 64 for each thread, or one for each stream if that is more.

**Tests.** `reading_ahead_changes_nothing`, `a_stream_that_reads_ahead_answers_like_one_that_does_not`

**Evidence.** Both readers member by member on 1,760 damaged files with three inflaters; commands on damaged files with 1, 2, 4
and 8 processors. 400 scans and queries, one after the other with one open reader, on each of nine damaged files: also after
188 to 241 failures in eight of them, each gives the records and the error of HTSJDK.

### EQH-BOXED-RECORDS Records behind a pointer

**Java.**
- `htsjdk/samtools/BAMFileReader.java`: `BAMFileIterator.next:923-928`, `BAMFileIterator.advance:930-952`

**Rust.**
- `src/main/rust/htsjdk/samtools/BAMFileReader.rs`: `BAMFileIterator::advance_input`
- `src/main/rust/htsjdk/samtools/SamReader.rs`: `SamReadIterator::next`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** The iterators return the same records and errors in the same order.

**Premises.** None.

**Argument.** A `BAMRecord` holds its `SAMRecord` in a box, and the look-ahead exchanges the boxes instead of the records. The
order of the steps is that of Java: a record that cannot be read leaves the look-ahead as it was, and one that fails its
validation has already replaced it. The check of the sort order gets a reference to the record that is returned.

**Limits.** None.

**Tests.** `a_reader_returns_records_and_errors_in_the_order_of_java`

**Evidence.** The comparisons for EQH-PACKED-TAGS.

### EQH-PACKED-TAGS Look-ups in packed tags

**Java.**
- `htsjdk/samtools/SAMRecord.java`: `SAMRecord.isValid:1969-2254`, `SAMRecord.getAttribute:1517-1524`,
  `SAMRecord.hasAttribute:1164-1166`
- `htsjdk/samtools/BinaryTagCodec.java`: `BinaryTagCodec.readTags:274-313`

**Rust.**
- `src/main/rust/htsjdk/samtools/BinaryTagCodec.rs`: `ScalarTags`, `ScalarTags::skim`
- `src/main/rust/htsjdk/samtools/BAMRecord.rs`: `BAMRecord::readGroup`, `BAMRecord::getAttribute`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::prepareLookup`, `SAMRecordAttributes::hasAttribute`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** This is for the read group in `isValid` and for the getters of a single attribute. If `ScalarTags::skim` accepts a
block of tags, `readTags` accepts it too, the cast of RG to a string succeeds, and `string`, `find` and `contains` return what a
look-up in the list of `readTags` returns. If `skim` refuses, the list is made at the point where Java makes it, with its errors.

**Premises.**

1. The index belongs to the bytes as they are. Records share the bytes through an `Arc`. Three functions change the tags of a
   record in place. `replace_output_bytes` and `try_stage_bam_program` are reached only through `validated_output_prefix`, which
   refuses a record whose tags have been indexed or decoded (`pending`). `DeferredTags::replace` changes indexed bytes, but only
   those that a writer has made (`canonical`) and that no other record shares (`Arc::get_mut`). It changes the index in the same
   step and drops the decoded list. A new edit in place has to do the one or the other.
   [branch: SAMRecord::validated_output_prefix, DeferredTags::replace] [code: ScalarTags::replace]
2. `skim` reads the whole block with the functions of the codec for the bounds of a field. It accepts at most 16 tags with
   different keys, all of them integers, characters or strings of ASCII that end with NUL. RG must be a string, CG must be absent,
   and no tag may start behind byte 65,535. [branch: ScalarTags::skim]
3. `readTags` has no effect besides its result. HTSJDK's codec can print one message, about a value beyond 32 bits, which no
   value of a BAM file has. [java: htsjdk/samtools/BinaryTagCodec.java: BinaryTagCodec.readTags:274-313]

**Argument.** Each accepted field takes the bytes that the codec takes for it, so both find the same fields. With different keys,
neither the order of the list nor the replacement of an earlier tag by a later one matters. So a hit is the field with this key,
decoded by the function that `readTags` uses, and a miss shows that the key is absent. No accepted value is null, so
`hasAttribute` needs no more than the index. An ASCII string is its own Java string. No
accepted value is an array, so nobody can change a shared one.

Java makes the list during the validation, or with SILENT at the first use. Here an accepted block gets one later or never. By
premise 3 nobody can see when it is made, and it cannot fail. Without CG, making it does not touch the CIGAR.

The validation asks for RG after the flags and before the position and the qualities, as in Java. An accepted block counts as
decoded wherever that can be seen: when attributes are cleared, for `isUnsignedArrayAttribute`, and for later edits. Under SILENT
the first getter does the check. Lists use the ordinary codec. For edits see EQH-PACKED-EDITS.

**Limits.** This gives no permission to copy tag bytes to an output. `BAMRecordCodec::writeDecoded` copies the variable part of a
record that nobody has changed, also with tags in an unusual order or with integers of an unusual width. All other tags are
encoded from the list, or as EQH-PACKED-EDITS says.

**Tests.** `the_index_of_packed_tags_agrees_with_the_list`, `unusual_tags_are_left_to_the_decoder`,
`single_tags_are_looked_up_like_in_the_list`

**Evidence.** `skim`, `string` and `find` against the full decoder for 200,000 random blocks and for mutations of them; traces of
getters, edits and errors; damaged tags with all stringencies.

### EQH-PACKED-EDITS Tags set, removed and written without a list

**Java.**
- `htsjdk/samtools/SAMRecord.java`: `SAMRecord.setAttribute:1596-1616`, `SAMRecord.getAttributes:1687-1695`
- `htsjdk/samtools/BAMRecord.java`: `BAMRecord.setAttribute:216-221`
- `htsjdk/samtools/BAMRecordCodec.java`: `BAMRecordCodec.encode:105-208`

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::edit_packed_tags`, `SAMRecord::set_tags_from`,
  `SAMRecord::encoded_tags`
- `src/main/rust/htsjdk/samtools/BinaryTagCodec.rs`: `ScalarTags::rewrite`, `ScalarTags::replace`,
  `encode`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** After any sequence of calls of `setAttribute`, the getters return the values, and an encoder writes the bytes, that they
return and write when each call changes the list of the tags. `set_tags_from` does what a call of `setAttribute` for each entry of
`getAttributes` of the source does, if `select` accepts its name. It asks `select` once for each entry.

**Premises.** The list is used unless 1 to 3 hold.

1. `ScalarTags::skim` accepts the block. So its tags have different keys, and the list of `readTags` is determined by the value of
   each key. [entry: EQH-PACKED-TAGS]
2. A new value is an `Integer` or a string of ASCII without NUL. The decoder gives back an equal value of the same class. The key is
   not CG, and RG gets a string. [branch: encode, SAMRecord::edit_packed_tag]
3. The result has at most 16 tags, and none starts behind byte 65,535. [branch: ScalarTags::rewrite, ScalarTags::replace]
4. `setAttribute` replaces the entry with this key, or puts a new one before the first larger key, or removes it. So the list of
   different ascending keys stays one. [java: htsjdk/samtools/SAMBinaryTagAndValue.java: SAMBinaryTagAndValue.insert:201-222]
5. The encoder writes the entries in the order of the list. The type of an integer depends on its value only.
   [java: htsjdk/samtools/BinaryTagCodec.java: BinaryTagCodec.writeTag:191-238]
6. For `set_tags_from`, all names of the source are ASCII, so that a name as a string and as a number are the same tag.
   [branch: SAMRecord::copy_packed_tags]
7. Bytes count as final (`canonical`) only if they come from `rewrite` or from `plain_tags`. For `plain_tags`, `append_plain` has
   written them with `writeTag` from a list with ascending keys. It refuses any other list.
   [code: DeferredTags::encoded, plain_tags] [branch: PackedRecords::append_plain]

**Argument.** `rewrite` walks through the tags by ascending key and merges the edits, which are ordered by key as well. So its bytes
hold exactly the entries that the list has after the edit. It copies strings and characters, and it writes an integer in the type
that `writeTag` chooses for its value. By 4 and 5 these are the bytes that the encoder makes of the list, and by 1 and 2 a later list
of them has equal values. `skim` accepts the result, and `rewrite` makes the index that `skim` would make. So the next edit starts
from the same state, and the claim follows by induction. By 7 all final bytes are of this kind, also those of a record that was
packed and is not from a BAM file. `encoded_tags` returns final bytes as they are, and for others the result of `rewrite` without
an edit.

`replace` makes the same change in final bytes. There the other tags have their form and order already,
so only one field changes, and the places behind it move by the difference of the lengths. It also drops what a getter has decoded.

The edited tags count as read, because `BAMRecord.setAttribute` decodes all of them first. By 1 this cannot fail and does not touch
the CIGAR. The encoded form of the record becomes invalid, as in Java. A clone shares the bytes until an
edit, and keeps the old ones.

The entries of `getAttributes` have different keys, so one merge gives what the single calls give in any order. If `select` accepts
none, Java makes no call. The record stays as it is, and so does its encoded form. If the merge is not possible, the single calls
follow, with the answers that `select` has given. All answers come before the first change.

**Limits.** The nodes of the list are new ones after an edit. HTSJDK gives them to subclasses only.

**Tests.** `edits_of_packed_tags_equal_edits_of_the_list`, `copied_tags_equal_single_calls`,
`a_copy_keeps_its_tags_when_the_original_is_edited`, `a_single_edit_equals_the_general_one`,
`tags_are_those_of_a_model_between_their_edits`, `packed_plain_records_are_edited_like_their_lists`,
`records_are_written_like_by_a_model_after_random_calls`

**Evidence.** 257,000 sequences of edits on single records against HTSJDK's classes: the same values, errors and bytes. In them
70,000 records went through `PackedRecords`, most of them without bytes from a BAM file, with edits before and after.

### EQH-PACKED-RECORDS Copies of records for other threads

**Java.** None. `PackedRecords` and `RecordUnpacker` replace nothing in HTSJDK.

**Rust.**
- `src/main/rust/htsjdk/samtools/PackedRecords.rs`: `PackedRecords`, `PackedRecords::push`, `RecordUnpacker`, `survives_bam`

**Compared with.** The record that was given to `push`. Processors: any. Stringency: any.

**Claim.** The record from `RecordUnpacker::unpack` has the state of the record given to `push`, except for what getters have
decoded, and it shares no memory with it but the header.

**Premises.**

1. Every field of `SAMRecord` is either copied, or `push` returns false unless the field has the value that `unpack` gives it: no
   file source, no transient attributes, reference names equal to those of the header. [branch: PackedRecords::append]
2. A record from a BAM file is made from its variable bytes. `reusableBAM` tells the writers too that they still hold for the name,
   the CIGAR and the tags. An edit in place does not invalidate them, therefore decoded bases are refused, and decoded
   qualities and tags with arrays are compared with the bytes. The mark of a changed form goes with them (EQH-TAG-EDITS,
   premise 11). [branch: PackedRecords::append_bam, read_tags]
3. The tags of other records are written as in a BAM file, if each value is one that the BAM decoder gives back and their order is
   that of the decoder. [branch: PackedRecords::append_plain, survives_bam]
4. The first getter of a tag takes a long CIGAR out of CG, and only this getter fails if it is damaged. A record from a BAM file
   whose decoded tags still contain CG is refused. [branch: read_tags]

**Argument.** By 1 to 4 the two records have equal fields. The tags of the new record count as read if those of the old one did. The
tags of a record that is not from a BAM file always count as read, and CG stays a tag, since HTSJDK does the same for a record
that is not a `BAMRecord`.

**Limits.** An error or a warning that a getter of the old record gave, and gives only once, comes again from the new one.

**Tests.** `unpacked_records_equal_the_packed_ones`, `edits_are_packed_or_refused`,
`tags_with_arrays_are_packed_with_their_present_values`, `a_record_whose_damage_was_reported_is_refused`,
`tags_of_plain_records_keep_their_values_and_their_state`

### EQH-PACKED-CHUNK Records that wait for the decision of a sampler

**Java.**
- `htsjdk/samtools/HighAccuracyDownsamplingIterator.java`: `HighAccuracyDownsamplingIterator.advance:110-137`,
  `HighAccuracyDownsamplingIterator.bufferNextChunkOfRecords:147-170`,
  `HighAccuracyDownsamplingIterator.readFromUnderlyingIterator:191-200`

**Rust.**
- `src/main/rust/htsjdk/samtools/HighAccuracyDownsamplingIterator.rs`: `RecordChunk`, `PackedChunk`, `Decisions`,
  `HighAccuracyDownsamplingIterator::bufferNextChunkOfRecords`
- `src/main/rust/htsjdk/samtools/DownsamplingIteratorFactory.rs`: `Rows`
- `src/main/rust/htsjdk/samtools/PackedRecords.rs`: `RecordUnpacker::unpack_owned`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** The iterator returns the records that Java returns, in the same order, with the same messages and counts, also if a
caller goes on after an error of the first stage of `ChainedDownsamplingIterator`.

**Premises.**

1. A record that comes back from `PackedRecords` equals the one that was packed. [entry: EQH-PACKED-RECORDS]
2. A record that is not packed is kept itself. [branch: PackedChunk::push]
3. Only a record with the stringency LENIENT warns in a getter, and such a record is not packed. [branch: PackedChunk::push]
4. A name has one place in the list of decisions, which is found when the record is read. It loses the place only if the chunk in
   which it was new is lost. [code: Decisions::register, Decisions::forget]
5. Java reads the next chunk only when it has returned or discarded all records of the last one, so by then it has a decision for
   each of their names.
   [java: htsjdk/samtools/HighAccuracyDownsamplingIterator.java: HighAccuracyDownsamplingIterator.advance:110-137]

**Argument.** Java looks a name up when it reads the record and again when it decides about it. By 5 the first look finds exactly
the names of earlier chunks, and the names that this chunk has already added are in its set. Together these are the names with a
place, by 4, so the same names count as new, and their order decides which of them are kept. The second look finds the decision that
belongs to the place. An error of the first stage leaves Java without the records of the chunk and without decisions about its new
names, and here both are removed. By 1 and 2 an accepted record is equal to the one that was read, and by 3 it does not repeat a
warning. An error in a getter of a packed record, for example at a damaged tag of a BAM record, comes from the returned record as it
would from the original one, by 1. HTSJDK asks the source for another record before it sees that the chunk is full. Only the reader
of a CRAM file can fail there, at a container that cannot be read, and the full chunk is lost too. `Rows` therefore asks after each
record and gives the error with it, so `ReaderDownsamplingIterator` returns the error and nothing of the chunk. A name that cannot
be read, in a damaged BAM record, fails as soon as the record is there, and the chunk is lost as with an error of the first stage.

**Limits.** The iterator over a reader ends after an error of the reader, whereas HTSJDK's asks the reader again. Only the iterator
over a reader packs its records. `ChainedDownsamplingIterator` and iterators over other sources keep them. A record with the
stringency LENIENT is never packed, and with the lists of places a chunk of such records takes about 4 % more memory than a list of
the records. The memory of the largest chunk is kept until the iterator is dropped. An accepted record has no part of the memory of
the record that the reader made. Nobody else has that one.

**Tests.** `packed_chunks_return_the_same_records`, `repeated_names_are_decided_like_in_htsjdk`,
`a_chunk_is_lost_with_an_error_like_in_htsjdk`, `a_full_chunk_is_lost_with_the_container_behind_it_like_in_htsjdk`,
`a_name_that_cannot_be_read_fails_like_in_htsjdk`

**Evidence.** The expected names in the last four tests are the answers of HTSJDK 5.0.0. Picard 3.5.0 and a program with this
iterator sampled 200 small SAM, BAM and CRAM files with both strategies, several proportions, accuracies, seeds and the three
stringencies, 2,232 runs: the same exit status, records, metrics and messages, apart from the class name in the line of an uncaught
exception. In 72 more runs one container of a CRAM file was damaged, in 17 of them right behind a full chunk of HighAccuracy: the
same exit status and the same records in the output that the failure leaves.

### EQH-HELD-MESSAGES Messages that wait

**Java.** None. `held_messages` replaces nothing in HTSJDK.

**Rust.**
- `src/main/rust/htsjdk/samtools/util/HeldMessages.rs`: `HeldMessage`, `Hold`, `hold`, `apart`,
  `Place`, `place`, `err_line`
- `src/main/rust/htsjdk/samtools/util/Log.rs`: `Log::message`

**Compared with.** Printing at once. Processors: any. Stringency: any.

**Claim.** Without `hold`, the messages of `Log` go to the same stream at the same time as without this module. With it they are the
same lines in the same order, and they go to the same stream when the holder prints them. `message` returns the line that the method
of its level would print at that time, or `None` if that method would print nothing. `apart` gives the messages of `f` to its caller.
Those that the caller prints with `release` are the same lines in the same order, at that time.

**Premises.**

1. A message is made on the thread that has called `hold`. [assumed: another thread prints at once]
2. The reader prints through `Log` or `err_line`. [assumed: a message that is printed in another way does not wait] The readers print
   in another way only the errors of the validation under LENIENT, and before the first record the warning about the length of an HTTP
   resource. The warning about an old index of a BAM file waits: it goes to `System.err` at its place among the other messages.

**Argument.** The list of a thread keeps the order. The text is complete when it is put into the list, so the time in a line of
`Log` is that of the event. A reader that prints when it is closed takes a `Place` when it finds the reason. Its
messages then stand at that place of the list. If the place is older than `hold`, or if the holder has printed it before the reader
is closed, they come later and are marked as early.

**Limits.** Messages that nobody has taken are lost when `Hold` is dropped, also in a panic. A second `hold` on one thread drops the
messages of the first.

**Tests.** `messages_of_the_thread_wait`, `messages_apart_wait_for_their_release`, `a_printed_place_loses_nothing`, `messages_of_the_cram_decoder_wait`

### EQH-PROGRESS Progress with little work for a record

**Java.**
- `htsjdk/samtools/util/AbstractProgressLogger.java`: `AbstractProgressLogger.record:52-89`, `AbstractProgressLogger.log:95-102`,
  `AbstractProgressLogger.record:104-121`, `AbstractProgressLogger.record:133-139`, `AbstractProgressLogger.reset:162-171`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/AbstractProgressLogger.rs`: `AbstractProgressLogger`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** The same calls print the same lines, apart from the times, and return the same values. A record whose name cannot be read
is an error in both and counts in neither. `recordRepeated(count, chrom, pos)`
is `count` calls of `recordPosition(chrom, pos)`. The call with the number `untilReport()`, counted from the next one, is the first
that prints a line.

**Premises.**

1. The caller of `withoutLog` never calls `log`. [assumed: `log` would name an old read or an old position; a debug build stops]
2. Fewer than 2^63 records are counted. [assumed: the count would wrap around, as in Java]
3. The getter of the read name changes nothing but whether the name is decoded.
   [java: htsjdk/samtools/BAMRecord.java: BAMRecord.getReadName:251-258]
4. `checkReadName` returns the error of the getter without decoding the name. [code: SAMRecord::checkReadName]
   [test: a_check_of_the_name_fails_like_the_getter]

**Argument.** `next` is the smallest count above `processed` that is 1 or a multiple of the period, so the comparison with `next` finds
the first record and each count that Java finds with the remainder. A period and its negative have the same multiples.

A line shows the position of its record, so the position of the records between two lines matters only for the steps back. Their number
matters only for the question whether it is above 1000, and it never falls. Above that `record` reads neither the contig nor the
position of a record that prints no line. The name of a read is in a line only above that number, and the line of `record` takes it
from the record. Only `log` needs what an earlier call has seen, and without `withoutLog` that is kept.

In `recordRepeated` only the first call can go back, because the others have the position before them. They change nothing but
the count and the lines.

**Limits.** A period of 0 is an error of the constructor. Java fails at the first record. The times depend on the clock. Java groups
the digits of the numbers as its default locale does. Here it is always a comma, as in English.

**Tests.** `lines_are_those_of_the_java_class`, `the_first_record_starts_the_clock`,
`progress_fails_at_a_name_that_cannot_be_read`

### EQH-EAGER-SCALARS Eager decoding with checked scalar tags

**Java.**
- `htsjdk/samtools/BAMRecord.java`: `BAMRecord.eagerDecode:139-147`

**Rust.**
- `src/main/rust/htsjdk/samtools/BAMRecord.rs`: `BAMRecord::eager_decode_with_scalar_tags`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::set_eager_scalar_tags`

**Compared with.** Ordinary eager BAM iteration. Processors: any. Stringency: any.

**Claim.** The opted-in sequential reader gives the same field values, errors, messages and encoded
records as the eager reader that constructs the list of tags.

**Premises.**

1. The reader checks the name, CIGAR, bases and qualities in the original order. Tags already decoded
   in that process stay decoded. [code: BAMRecord::decode_through_qualities, BAMRecord::checkScalars]
2. The index accepts only complete, distinct scalar fields with no CG. [entry: EQH-PACKED-TAGS]
3. Rewriting with no edits gives the bytes of the ordered list, with the same values and types.
   [entry: EQH-PACKED-EDITS]

**Argument.** At the point where the list would be made, an accepted block cannot fail or emit a
message. The index and rewritten bytes represent the entire list. The integer widths can change,
but decoding a value above the signed integer range still gives a long and every smaller integer
still gives an integer. Subsequent reads and edits obey premises 2 and 3. On refusal the ordinary
decoder runs at the same point. Both paths finish eager decoding and discard the original frame.

**Limits.** This is a value comparison for factory readers. The internal tag nodes may be constructed later.

**Tests.** `kept_scalar_tags_are_those_of_the_list`, `edits_of_packed_tags_equal_edits_of_the_list`

### EQH-COUNT-BASES Borrowed BAM bases and scores

**Java.** None. This is a read-only view for a locus counter.

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::packed_bases_and_qualities`

**Compared with.** The ordinary array getters. Processors: any. Stringency: any.

**Claim.** On success, decoding the packed sequence for the returned score count yields the bases of
the ordinary getter and the scores equal those of the quality getter.

**Premises.**

1. The original frame is still available and no base array has been assigned or recovered.
   [branch: SAMRecord::packed_bases_and_qualities, SAMRecord::pending_sequence_bytes]
2. The quality view is either the current array of matching length or an untouched complete BAM field
   with no missing-quality sentinel. [branch: SAMRecord::packed_bases_and_qualities, SAMRecord::pending_sequence_bytes]

**Argument.** Both paths slice the same bytes at the original base offset for the ceiling of half
the declared length. That is the input of the ordinary unpacker. An unused low nibble has no score.
If validation already fetched the scores, the current shared array includes any later edits.

After `setReadBases(null)` both decode the original bytes again, as HTSJDK does.

**Limits.** The view does not populate array caches. Callers must use the ordinary getters on refusal.

**Tests.** `packed_bases_are_those_of_the_getters`

### EQH-DEFERRED-FIELDS Fields that cannot fail later

**Java.**
- `htsjdk/samtools/BAMRecord.java`: `BAMRecord.eagerDecode:139-147`

**Rust.**
- `src/main/rust/htsjdk/samtools/BAMRecord.rs`: `BAMRecord::can_defer_fields`
- `src/main/rust/htsjdk/samtools/BinaryTagCodec.rs`: `BinaryTagCodec::complete_tags`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::check_fields`

**Compared with.** `eagerDecode` at the same point. Processors: any. Stringency: any.

**Claim.** If `can_defer_fields` returns true, decoding the fields of the record at any later time gives the values that decoding
them at once gives, without an error and without a message. If it returns an error, that is the first error of `eagerDecode`. If it
returns false, nothing is known, and the caller decodes at once. In each case it writes the messages that `eagerDecode` writes up to
that point. `check_fields` returns the error that `SAMRecord::eagerDecode` and
then `tryGetBinaryAttributes` return, or none if they return none.

**Premises.**

1. Nobody has changed the record before `can_defer_fields` or made a list of its tags. A validation may have decoded its name, its
   CIGAR and its qualities, and may have checked its tags without a list. [branch: BAMRecord::can_defer_fields]
2. The encoded form of a record does not change while a field is still packed. [type: BAMVariableData]
3. `check_fields` looks at the encoded tags only as long as nobody has decoded them, and these bytes are the ones that a getter
   decodes. [code: SAMRecord::check_fields]

**Argument.** `eagerDecode` decodes the name, the CIGAR, the bases, the qualities and the tags in this order. `can_defer_fields`
decodes the first two, with their errors. Under STRICT and LENIENT a CIGAR is validated when it is decoded for the first time, which
gives the only messages of `eagerDecode`. Both functions decode it by the same call, or find it decoded by an earlier validation. Bases and qualities are cut out of the encoded form, which can only fail if the form is
too short, and this is checked. The tags are complete and have the types A, c, C, s, S, i, I, f, Z or, if the caller allows it, B.
For these the decoder of a tag reads what `complete_tags` has checked. A tag of type H or CG makes the result false. `check_fields`
decodes the first four fields in the same order. By 3 it skips the tags only if their decoder cannot fail, and otherwise calls the
getter, which also takes a long CIGAR out of CG.

**Limits.** After `check_fields` the record keeps its encoded form, which `eagerDecode` drops. A writer that gets the record then
copies this form instead of encoding the fields again.

**Tests.** `deferred_fields_decode_like_at_once`, `only_a_record_as_it_was_read_keeps_fields_packed`,
`check_fields_fails_like_eager_decode`

**Evidence.** Commands on damaged BAM files, compared with an eager reader.

### EQH-READ-END-PROJECTION Read ends without a record

**Java.** None. `BAMFileIterator` returns full records.

**Rust.**
- `src/main/rust/htsjdk/samtools/BAMFileReader.rs`: `BAMFileIterator::project_read_end`,
  `BAMFileIterator::advance_read_end`, `ReadEndScan`, `BAMFileIterator::project_cigar_coordinate`,
  `BAMFileIterator::fragment_ids`
- `src/main/rust/htsjdk/samtools/SamReader.rs`: `CompactReadEnd`, `Materialize::keep_after_failure`
- `src/main/rust/htsjdk/samtools/BinaryTagCodec.rs`: `BinaryTagCodec::scalar_ids`, `BinaryTagCodec::scan_ascii_tags`

**Compared with.** The full record of the same iterator. Processors: any. Stringency: SILENT.

**Claim.** In a packed scan with eager decoding, the iterator returns a `CompactReadEnd` for a record only if all
of this holds, and otherwise the full record.

- The record lies in one inflated block.
- It is paired, mapped and primary, passes the vendor filter, and is either first or second of its pair.
- Its mate is mapped to the same reference, which is in the header.
- The name is not empty and is ASCII without NUL.
- The CIGAR is a single M over the whole read, which is not empty.
- The first quality is not 255, so the qualities are present.
- The tags are complete: at most 16, all different, no array, none of type H, no CG. RG is a string of ASCII and
  names a read group of the header. PG is absent or a string of ASCII. It may be empty or unknown to the header.

Name, read group, PG, reference, alignment start, 5' coordinate, strand, first of pair and the sum of the qualities
from 15 on, limited as in `DuplicateScoringStrategy`, are those of the record. A refused record is not consumed.
Record `k + 1` is read before record `k` is returned, for both forms, so an error appears at the same call. After an error
the next call returns what the ordinary iterator returns.

A `ReadEndScan` takes more records in the same form, and its other conditions are those above:

- Every scan of this kind takes a CIGAR of 2 to 16 operators: an S at each end or none, and between them M that alternate with
  single I or D. No length is 0, the lengths add up to the read, and the alignment ends on the reference.
- `with_fragments` also takes unpaired reads that are mapped and primary, pass the filter and have no field of a mate. Their
  names are of printable characters without `@`, and no quality is above 93. The marker says that such a row is a fragment.
- `with_fragments` also takes tables of more than 256 bytes, and any table of a fragment: at most 32 different keys of a letter
  and a letter or digit, no CG, printable text, integers, floats and arrays. RG is there and not empty.
- Without `with_program_ids` a record with a PG is returned in full. With it the row has the value of PG.
- `into_mapped_length_ends` scores with the length of the alignment on the reference, as `TOTAL_MAPPED_REFERENCE_LENGTH` does
  without the CIGAR of the mate.

**Premises.**

1. The scan is a packed one with eager decoding under SILENT, without a filter or a source to attach.
   [branch: BAMFileIterator::project_read_end]
2. For such a record eager decoding cannot fail. [entry: EQH-DEFERRED-FIELDS]
3. If the record after a compact row cannot be read, the row is still the next one. If that record fails later, it is the next one
   itself. [code: Materialize::keep_after_failure]
   [java: htsjdk/samtools/BAMFileReader.java: BAMFileIterator.advance:930-952]

**Argument.** Each condition is tested on the encoded form with the layout of the BAM format. The position of the
format counts from 0. So the alignment start is that position plus 1, which is also the 5' coordinate on the
forward strand. On the reverse strand this is the position plus the length of the read, because a single M covers
as many reference bases as read bases. With several operators the end is the position plus the lengths of M and D. S does not
move the start or the end, and the 5' coordinate is the unclipped one, so the S at that end is taken off or added.

**Limits.** The compact form lacks everything else of the record.

**Tests.** `read_ends_without_a_record_are_those_of_the_record`, `read_ends_of_fragments_and_gaps_are_those_of_the_record`

### EQH-QUALITY-PROJECTION Qualities without a record

**Java.** None. `BAMFileIterator` returns full records.

**Rust.**
- `src/main/rust/htsjdk/samtools/BAMFileReader.rs`: `BAMFileIterator::project_read_quality`,
  `BAMFileIterator::advance_read_quality`, `quality_only_span`
- `src/main/rust/htsjdk/samtools/SamReader.rs`: `QualityScan`, `ReadQualityInput`, `MetricQualityView`, `MetricAlignment`
- `src/main/rust/htsjdk/samtools/BinaryTagCodec.rs`: `BinaryTagCodec::scalar_mate_quality`

**Compared with.** The full record of the same iterator. Processors: any. Stringency: STRICT for `into_read_qualities`, SILENT for
`into_metric_qualities` and `into_alignment_metrics`. With another one every row has its record.

**Claim.** In a packed scan without eager decoding, a row without a record has the name, the qualities, the flags and the bases of
its record, as far as the kind of the scan gives them. A `MetricAlignment` has the start, the mapping quality and the insert size of
the record, the start of its mate, the length of the alignment in MC and the value of MQ. All other rows have their record. The
messages and errors come at the same calls as those of the ordinary iterator.

**Premises.**

1. The scan is a packed one without eager decoding, a filter or a source to attach, with the ordinary factory.
   [branch: BAMFileIterator::project_read_quality]
2. A row without a record lies in one inflated block. It is a primary read of a proper pair on one reference of the header, on the
   strand opposite to its mate, and passes the filter. Its name is not empty and is ASCII without NUL, and the first quality is not
   255. The mate starts on the reference, and the alignment lies on it. The CIGAR is a single M over the read. For
   `into_metric_qualities` it can also be S M, M S, M I M or M D M. [branch: BAMFileIterator::project_read_quality]
3. Under STRICT the validation has nothing against such a record. It has an RG of the header, no PG, and at most 16 different tags
   without arrays. [branch: BAMFileIterator::project_read_quality, BinaryTagCodec::scalar_ids]
   [java: htsjdk/samtools/SAMRecord.java: SAMRecord.isValid:1969-2254]
4. A row with a `MetricAlignment` begins its tags with an MC of a single M, and its mapping quality is not 0. A row of both scans
   for metrics has neither OQ, SA nor XN. [branch: SAMRecord::checked_mate_length, BinaryTagCodec::scalar_mate_quality]
5. What the next call returns after an error is that of EQH-READ-END-PROJECTION, premise 3.
   [code: Materialize::keep_after_failure]

**Argument.** Each value is cut out of the encoded form with the layout of the BAM format. The flags that are allowed imply that the
read is neither secondary nor supplementary. Under SILENT nothing is validated. Under STRICT the validation asks for the flags of
a pair, both positions, the insert size, the mapping quality, the CIGAR against the length of the read, and RG. By 2 and 3 none
of these has an error, so there is no message. A refused record is not consumed, so the ordinary path reads it.

**Limits.** A row without a record lacks everything else, in particular the tags and the CIGAR. `getReadName` and `getBaseQualities`
return None for a damaged field of a full record, whose error `tryGetReadName` and `tryGetBaseQualities` give.

**Tests.** `qualities_without_a_record_are_those_of_the_record`,
`a_reader_of_another_format_gives_ordinary_records_to_each_scan`

### EQH-INDEX-PROJECTION Index entries without a record

**Java.**
- `htsjdk/samtools/BAMIndexer.java`: `BAMIndexer.processAlignment:126-137`

**Rust.**
- `src/main/rust/htsjdk/samtools/BAMFileReader.rs`: `BAMFileIterator::project_index_alignment`, `BAMFileIterator::index_frames`
- `src/main/rust/htsjdk/samtools/BAMIndexer.rs`: `BAMIndexInput`, `BAMIndexer::processInput`
- `src/main/rust/htsjdk/samtools/SamReaderFactory.rs`: `FactorySamReader::index_records`
- `src/main/rust/htsjdk/samtools/StreamInflatingIndexingOutputStream.rs`: `Indexer::index_bam`

**Compared with.** `processAlignment` for each record of the ordinary iterator. Processors: any. Stringency: any.

**Claim.** `processInput` for each row of `index_records` changes the index as `processAlignment` for the record would, and returns the
same error. `offsets` gives the place of the record. The iterator gives the same messages and errors at the same calls.

**Premises.**

1. The records get their source, there is no eager decoding, no filter, and the ordinary factory.
   [branch: BAMFileIterator::index_frames]
2. A row without a record lies in one inflated block. The record before it has a position and the same reference. It is mapped with
   a single M over the read. The alignment lies on the reference and ends before the limit of a BAI file. The reference of its mate is in the header.
   [branch: BAMFileIterator::project_index_alignment]
3. If the stringency is not SILENT, the validation has nothing against the record. It is not paired and has no field of a mate, or
   it is one end of a pair, whose mate is mapped to the same reference. There are at most 16 different tags without arrays, and an RG
   is in the header. [branch: BAMFileIterator::project_index_alignment, BinaryTagCodec::scalar_ids]
   [java: htsjdk/samtools/SAMRecord.java: SAMRecord.isValid:1969-2254]
4. What the next call returns after an error is that of EQH-READ-END-PROJECTION, premise 3. [code: BAMFileIterator::index_frames]

**Argument.** A reader of another format than BAM gives each record in full, and `processInput` calls `processAlignment` for it.
The indexer asks a record for its reference, start, end, unmapped flag, bin and place. With a single M the end is the
start plus the length of the read minus 1, and the bin follows from start and end. The place is the position of the stream before
and after the frame, as for a record. `processInput` counts the record as mapped and calls the same function with these values. An
error of `processAlignment` for such a record would need a reference that is not the current one, a position beyond the limit or no
place. By 2 the indexer has already compared the reference for the record before, or failed there, and the others are excluded.

The indexer of a stream asks for the same rows from a reader without read-ahead. A row without a record takes nothing from
the stream, since it lies in the block that is already inflated. So the stream is where it would be with records if one fails.

**Limits.** An error of the index that belongs to a row without a record lacks its name. By the argument there is none, unless
the caller goes on after an error, leaves out rows or uses the header of another file.

**Tests.** `an_index_without_records_is_that_of_the_records`, `the_index_of_a_stream_is_that_of_its_records`,
`an_index_of_unsorted_records_fails_behind_one_without_a_position`,
`a_reader_of_another_format_gives_ordinary_records_to_each_scan`

### EQH-PACKED-VALIDATION Validation that leaves fields encoded

**Java.**
- `htsjdk/samtools/SAMRecord.java`: `SAMRecord.isValid:1969-2254`
- `htsjdk/samtools/BAMFileReader.java`: `BAMFileIterator.advance:930-952`

**Rust.**
- `src/main/rust/htsjdk/samtools/BAMRecord.rs`: `PackedInput`
- `src/main/rust/htsjdk/samtools/BAMFileReader.rs`: `TagTraversal`, `LastUse`, `BAMFileIterator::with_tag_policy`,
  `BAMFileIterator::advance_input`, `validate_record`
- `src/main/rust/htsjdk/samtools/SamReaderFactory.rs`: `FactorySamReader::final_bam_tag_iterator`,
  `FactorySamReader::coordinate_sort_iterator`

**Compared with.** The ordinary iterator of the same reader. Processors: any. Stringency: STRICT, for `coordinate_sort_iterator` also
LENIENT. With another one both do the same.

**Claim.** The iterators return equal records and give the same messages and errors at the same calls.

**Premises.**

1. The input is a local file without eager decoding or a source to attach, with the ordinary factory. `final_bam_tag_iterator` and
   `coordinate_sort_iterator` go through the whole file. The other cases are a packed scan and a query after
   `prepare_packed_bam_queries`. [branch: BAMFileIterator::with_tag_policy, BAMFileIterator::advance_input]
2. The tags stay encoded if they are a block that `skim` accepts. In a pass over a whole file they can also have more than 256
   bytes, if they are 32 or fewer different keys without CG, printable text, integers, floats and arrays.
   [branch: PackedInput::readGroup, PackedInput::table_group] [entry: EQH-PACKED-TAGS]
3. The lengths of the CIGAR and the qualities are only taken from the encoded form if the tags were accepted, nobody has set the
   qualities, the CIGAR is M that alternate with single I or D over the read and on the reference, and the name is ASCII without
   NUL. [branch: PackedInput::checkedLengths, PackedInput::has_plain_cigar]
4. The user does not share, change or keep a record beyond the pass.
   [assumed: the callers of the functions of `FactorySamReader`]

**Argument.** The validation is the same function for both and asks for the same things in the same order. By 2 the tags can be
decoded without an error, there is no CIGAR in CG, and the value of RG is the only one that it asks for. By 3 the CIGAR has no error
of its own and covers as many bases as the read has. The qualities are none if the first one is 255, and otherwise as many as
the bases. In all other cases the ordinary getters answer. A getter that decodes a field later finds the same bytes.

**Limits.** In Java the validation decodes the tags, so a shallow clone of the record shares the array of a tag with it. Here the
clone can have an array of its own, which shows after an edit in place. Premise 4 excludes that.

**Tests.** `records_of_a_private_pass_are_validated_like_any_other`,
`a_reader_of_another_format_gives_ordinary_records_to_each_scan`

### EQH-TAG-EDITS Tags edited in the encoded form

**Java.**
- `htsjdk/samtools/SAMRecord.java`: `SAMRecord.setAttribute:1596-1616`
- `htsjdk/samtools/SAMBinaryTagAndValue.java`: `SAMBinaryTagAndValue.insert:201-222`

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::try_stage_bam_program`,
  `SAMRecord::try_insert_bam_strings_with_buffer`, `SAMRecord::updated_output_bytes`,
  `SAMRecord::replace_output_bytes`, `SAMRecord::validated_output_prefix`, `BAMProgramEditor`,
  `SAMRecord::try_insert_unordered_bam_strings`, `SAMRecord::try_mask_bam_ranges`,
  `SAMRecord::try_trim_bam_for_output`, `SAMRecord::try_stage_final_bam_program`,
  `SAMRecord::try_replace_bam_program`, `SAMRecord::try_stage_bam_without_dt`
- `src/main/rust/htsjdk/samtools/BinaryTagCodec.rs`: `BinaryTagCodec::merge_scalars`,
  `BinaryTagCodec::insert_unordered_strings`, `BinaryTagCodec::canonical_trim_tags`,
  `BinaryTagCodec::stage_without_dt`, `BinaryTagCodec::replace_program`, `BinaryTagCodec::stage_wide_program`

**Compared with.** `setAttribute`, `setReadBases`, `setBaseQualities` and `setCigar` for each edit, and then the encoder. Processors: any. Stringency: SILENT.

**Claim.** Each public function either makes all given edits in the encoded form or refuses and changes
nothing. If it accepts, the encoded form has the bytes that Java writes for the record after a call of
`setAttribute` with each string, and with null for each tag that the caller declares absent. For
`try_mask_bam_ranges` and `try_trim_bam_for_output` these are the bytes after calls of the setters with the masked
or trimmed bases and qualities, and with the new CIGAR.

**Premises.** The functions refuse a record unless all of this holds.

1. The stringency is SILENT. The encoded form is the one that was read, or what these functions have made of it. No
   setter was called for a part of it, and its bases, qualities and tags have not been handed out.
   [branch: SAMRecord::validated_output_prefix, SAMRecord::pending_sequence_bytes]
2. The name is not empty and is ASCII without NUL. [branch: SAMRecord::validated_output_prefix]
3. There are 1 to 64 CIGAR operators, all known. A single one is M over the whole read. Several have no zero
   length, add up to the read length and are not the marker S, N of a long CIGAR.
   [branch: SAMRecord::validated_output_prefix]
4. The read is not empty, the first quality is not 255, and the unused half byte after an odd number of
   bases is 0. [branch: SAMRecord::pending_sequence_bytes]
5. The tags are strictly increasing by their 16-bit key. They have the types Z with ASCII text, c or C. None is
   CG or one of the tags to insert, or one that the caller declares absent. [branch: BinaryTagCodec::merge_scalars]
   The functions that take tags in any order need a block for `ScalarTags::skim`, whose list `ScalarTags::rewrite`
   writes [entry: EQH-PACKED-EDITS]. Only a final pass takes more than 256 bytes of tags: with distinct keys, no CG, PG
   or DT, printable text, integers, finite floats and arrays of bytes, in any order.
   [branch: BinaryTagCodec::stage_wide_program, BinaryTagCodec::scan_ascii_tags]
6. The strings to insert are ASCII without NUL, with increasing keys. [branch: SAMRecord::updated_output_bytes]
7. For `try_stage_bam_program` there are at most 16 tags and 4,096 bytes, RG has the type Z, and the record has
   the only reference to the encoded form. [branch: SAMRecord::try_stage_bam_program, BinaryTagCodec::merge_scalars]
8. A range to mask lies inside of the read. [branch: SAMRecord::try_mask_bam_ranges]
9. A trimmed read keeps at least one base and loses at least one, its qualities are below 128, the new CIGAR has its
   length and no zero lengths, there is neither BI nor BD, and no read group has a flow order.
   [branch: SAMRecord::try_trim_bam_for_output, BinaryTagCodec::canonical_trim_tags]

After they have accepted a record:

10. If the bases or the qualities of the record are asked for, its encoded form is not written any more, also after a
    sort has packed the record. [branch: SAMRecord::reusableBAM]
11. Each place that makes an encoded form from another one copies the mark `edited`. Only a form that comes from a
    decoder starts without it. [code: PackedRecords::append_bam, BamFields::unpack, SAMRecord::retainBAM]

**Argument.** After a call of `setAttribute`, Java encodes the whole record anew. By 1 to 4 this gives the same
name, CIGAR, bases and qualities, because each has only one encoding then. Java inserts a new tag before the
first larger key, and the tags are in this order already. Text is written as it is. Java writes an integer in the
smallest type, signed types first. So c stays c, C stays C from 128 on, and a C below 128 becomes c.
`merge_scalars` does the same. A record with other references to its encoded form is copied first
(`Arc::make_mut`) or refused. `BAMProgramEditor` keeps the last tags and their new form, and gives this form again only
for the same tags and read length. A masked base is N, which has the code 15 in its half byte, and a masked quality is 0.
A read that starts at an odd base is shifted by half a byte, and the unused half byte at its end is 0, as the encoder
writes it.

`setAttribute` also makes the encoded form invalid, with null too, even if there is no such tag. So a call that only
declares tags absent changes a C below 128 to c, here and in Java. From then on Java writes bases and qualities that
were edited in place. By 10 and 11 such an edit is written here too, because the record is encoded from its fields.
Nothing else can be edited in place: by 5 only a record of a final pass has arrays among its tags, which nobody edits
between this call and the writer, and names, texts and the CIGAR cannot be changed without a setter.

**Limits.** After an accepted edit, `getVariableBinaryRepresentation` and `getAttributesBinarySize` still return the
encoded form and the size of its tags. In Java they return null and -1 after `setAttribute`. An edit of an array in place
after `try_stage_final_bam_program` or `BAMProgramEditor::stage` is not written.

**Tests.** `staged_strings_equal_calls_of_set_attribute`, `staged_edits_of_a_final_pass_write_what_the_setters_write`,
`clones_and_getters_after_staged_strings_are_those_of_a_model`

**Evidence.** Whole BAM files, compared byte by byte with the ordinary path and with Java.

### EQH-MATE-TAGS Mate tags in the encoded form

**Java.**
- `htsjdk/samtools/SamPairUtil.java`: `SamPairUtil.setMateInfo:239-313`

**Rust.**
- `src/main/rust/htsjdk/samtools/SamPairUtil.rs`: `SamPairUtil::setMateInfoForBamOutputWithBuffer`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::stage_mate_tags`, `SAMRecord::append_mate_tags`, `SAMRecord::commit_mate_tags`
- `src/main/rust/htsjdk/samtools/BinaryTagCodec.rs`: `BinaryTagCodec::replace_mate_tags`

**Compared with.** `setMateInfoWithCigar`, which is Java's method, and then the encoder. Processors: any. Stringency: any.

**Claim.** Both records are encoded to the bytes that they are encoded to after `setMateInfoWithCigar`.

**Premises.**

1. The shortcut takes two mapped records whose encoded form is the one that was read, with the conditions 1 to 5 of
   EQH-TAG-EDITS, except that MC and MQ may be present as a string or one byte. [entry: EQH-TAG-EDITS]
   [branch: SAMRecord::stage_mate_tags, SamPairUtil::setMateInfoForBamOutputWithBuffer]
2. The fields of the mate are written from the record, not from the encoded form. [entry: EQH-RECORD-OUTPUT]

**Argument.** The new tags of both records are made before either is changed, from the mapping quality and the CIGAR of the other one,
which `setMateInfo` does not change. Java replaces a tag that is present at its place and inserts a new one before the first larger key. As the
keys ascend, dropping MC and MQ and inserting both by their key gives the same list. MQ is written in the smallest type, signed
first. Without mate CIGARs MC is dropped, as Java does with the value null. If the tags cannot be made, nothing has been
changed. If a commit fails, `setMateInfoWithCigar` runs and sets every field and tag again.

**Limits.** None.

**Tests.** `staged_mate_tags_equal_set_mate_info`

**Evidence.** FixMateInformation on whole BAM files, byte by byte against Java and the ordinary path.

### EQH-RECORD-OUTPUT Output of a record

**Java.**
- `htsjdk/samtools/BAMRecordCodec.java`: `BAMRecordCodec.encode:105-208`

**Rust.**
- `src/main/rust/htsjdk/samtools/BAMRecordCodec.rs`: `BAMRecordCodec::writeDecoded`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** Reference, position, bin, mapping quality, flags and mate fields are written from the fields of the
record. Name, CIGAR, bases, qualities and tags come from the encoded form while that is valid.

**Premises.**

1. Every setter of one of the second group makes the encoded form invalid, except `setReadString` with "*", as in
   Java. [code: SAMRecord::invalidate_bam, SAMRecord::reset_bam_field, SAMRecord::reusableBAM]
2. Under LENIENT and STRICT the name can be read. [assumed: a reader has validated the record, see the limits]
3. `encodeBAMTo` gets no record on which `setReadString` was called with "*". [assumed: nothing checks this]

**Argument.** `writeFixed` writes the first group. `getVariableBinaryRepresentation` returns the encoded form only if
it is valid, as in Java. Otherwise the parts are encoded in Java's order, with bases and qualities taken from the
encoded form if nobody has asked for them.

**Limits.** Without premise 2, for a record whose name has the length 0, HTSJDK and `encodeBAMTo` fail under LENIENT and
STRICT: they validate the CIGAR and need the name for the message. The encoder for `SAMRecord` writes the encoded form.
A reader validates every record under these stringencies before it returns it, and fails there, like HTSJDK. So
only a caller that sets the stringency of a record after reading it can see the difference.

Without premise 3, `encodeBAMTo` fails with "Mismatch between read length and quals length" if another setter was
called too. HTSJDK and the encoder for `SAMRecord` then write a record without the bases that its length states, and
the file cannot be read.

**Tests.** `records_are_written_like_by_a_model_after_random_calls`, `edits_in_place_are_written_like_by_a_model`,
`long_cigars_are_read_from_their_tag_and_written_to_it`

### EQH-RECORD-HASH Hash of a record

**Java.**
- `htsjdk/samtools/SAMRecord.java`: `SAMRecord.hashCode:1924-1941`

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::hashCode`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** `hashCode` can fail in two operations only: in `eagerDecode`, and then in the look-up of the tags with
`tryGetBinaryAttributes`. A program that keeps records without hashing them has to make these two calls where Java
would hash a record, to get the same error at the same place.

**Premises.**

1. The other operations read fields that these two have decoded. [code: SAMRecord::hashCode]

**Argument.** Java decodes all fields first. A field that cannot be decoded fails there. In Java the tags are decoded by
`eagerDecode` of `BAMRecord`, here by the second call if the first has left them packed.

**Limits.** None.

**Tests.** `a_hash_fails_where_the_fields_are_decoded`

### EQH-INDEX-WINDOW Index of a BAM file read through a window

**Java.**
- `htsjdk/samtools/MemoryMappedFileBuffer.java`: `MemoryMappedFileBuffer.readBytes:27-29`, `MemoryMappedFileBuffer.readInteger:32-34`,
  `MemoryMappedFileBuffer.readLong:37-39`
- `htsjdk/samtools/AbstractBAMFileIndex.java`: `AbstractBAMFileIndex.query:264-332`, `AbstractBAMFileIndex.skipToSequence:415-450`
- `htsjdk/samtools/DiskBasedBAMFileIndex.java`: `DiskBasedBAMFileIndex.getSpanOverlapping:59-69`

**Rust.**
- `src/main/rust/htsjdk/samtools/MemoryMappedFileBuffer.rs`: `MemoryMappedFileBuffer`
- `src/main/rust/htsjdk/samtools/AbstractBAMFileIndex.rs`: `AbstractBAMFileIndex::read_content`, `AbstractBAMFileIndex::skipBins`
- `src/main/rust/htsjdk/samtools/DiskBasedBAMFileIndex.rs`: `DiskBasedBAMFileIndex::getSpanOverlapping`

**Compared with.** (a) A read of the file for each value. (b) `AbstractBAMFileIndex::query`, which follows Java.
Processors: any. Stringency: any.

**Claim.** (a) Each operation of the buffer gives the bytes, the position and the error that it gives when every
read goes to the file. (b) `getSpanOverlapping` gives the same span or error when `read_content` leaves out the
bins outside the region.

**Premises.**

1. Nobody changes the file while the index is open. [assumed: the limits say what happens otherwise]
2. The window holds the bytes of the file from `window_start` on, or nothing.
   [code: MemoryMappedFileBuffer::move_window]
3. `getSpanOverlapping` uses only `getAllChunks` and the linear index of the content.
   [code: DiskBasedBAMFileIndex::getSpanOverlapping]

**Argument.** (a) The checks for a closed buffer and for the end of the file come before the window is used, and the
position moves only after a successful read. If the window cannot be filled or is too small, the value is read from
the file, with the errors of that read. (b) A bin outside the region has an empty list of chunks and adds nothing to
`getAllChunks`. It is read, and its number is checked, in either case, so that an error comes at the same place. Two
bins with one number are both inside the region or both outside, so the later one replaces the earlier one as in Java.

While skipping an earlier reference, a damaged chunk count can move the cursor backwards. If a backwards skip
lands at the same position twice, the intervening bins repeat. Each skip depends only on the bytes at that position.
Skipping whole repetitions leaves the cursor unchanged. Reading the remaining bins gives the same linear count
and subsequent error or span. A stream that ignores negative skips never enters this case.

**Limits.** If the file is overwritten while it is open, up to 64 KiB can still have their old content. If it becomes
shorter, a read behind the new end is an error of the system. Java maps the file: it sees new content at once, and
the JVM reports an error of its own behind the new end.

**Tests.** `a_window_is_the_file`, `bins_outside_the_region_can_be_left_out`, `a_backward_skip_can_repeat_the_same_bins`

**Evidence.** 654 runs on files with intact, cut and overwritten indexes against Java, among them indexes larger
than three windows with damage at the borders of the windows. Another 100 comparisons covered backward skips
with varying cycle lengths and bin counts.

### EQH-RECORD-TEXT Lines of SAM text made at once

**Java.**
- `htsjdk/samtools/SAMTextWriter.java`: `SAMTextWriter.writeAlignment:123-131`,
  `SAMTextWriter.writeAlignmentNoNewline:134-179`, `SAMTextWriter.getSAMString:182-186`
- `htsjdk/samtools/util/AsciiWriter.java`: `AsciiWriter.write:71-84`
- `htsjdk/samtools/TextTagCodec.java`: `TextTagCodec.encode:59-86`, `TextTagCodec.encodeUnsignedArray:125-131`

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::append_line`, `SAMRecord::append_tags`
- `src/main/rust/htsjdk/samtools/BinaryTagCodec.rs`: `ScalarTags::append_text`
- `src/main/rust/htsjdk/samtools/SAMTextWriter.rs`: `SAMTextOutput::line`
- `src/main/rust/htsjdk/samtools/util/AsciiWriter.rs`: `AsciiWriter::copy_bytes`

**Compared with.** Java, for a writer that gets each field in a call of its own. Processors: any. Stringency: any.

**Claim.** For every sequence of records, the stream behind a SAM text writer gets the same calls with the same bytes, and each
record gives the same error or none. `getSAMString` returns the same string or error.

**Premises.**

1. `append_line` appends the fields in the order in which Java writes them, and returns at the first one that fails. What it has
   appended by then are the fields before it and their tabs. [code: SAMRecord::append_line]
2. `append` of the tag codec leaves the text as it was if it fails, because Java encodes a tag before it writes a part of it.
   [code: TextTagCodec::append]
3. The calls for the stream depend on the sequence of characters that reaches `AsciiWriter` and not on how it is cut into calls:
   the buffer is written when it is full. [java: htsjdk/samtools/util/AsciiWriter.java: AsciiWriter.write:71-84]
4. The list of `readTags` has the tags in the order of their keys, and `skim` accepts only different keys.
   [java: htsjdk/samtools/SAMBinaryTagAndValue.java: SAMBinaryTagAndValue.insert:201-222] [entry: EQH-PACKED-TAGS]
5. `append_text` accepts names and characters of ASCII only. If it refuses, it leaves the text as it was. The strings are
   ASCII because `skim` accepts no others. [branch: ScalarTags::append_text] [branch: ScalarTags::skim]

**Argument.** `line` passes the appended text to the writer, also after an error, and then returns the error. By 1 and 2 this is
the text that Java has written up to there, and by 3 the calls are the same. If the stream fails, its error comes before that of a
later field in both ways: the text up to that field is written first. A text that is empty is not written, so an error of the
first field comes before that of a closed stream. `copy_bytes` cuts at the same places as the loop over characters. The low byte
of an ASCII character is the character.

By 4 and 5 the text of packed tags is that of the list: a string without its NUL, a character, and any integer as `i` with its
value, which has the same digits as an `Integer` or a `Long`. If `append_text` refuses, the list is used.

**Limits.** If the stream fails at a field, the later fields of this record have been read already. The program can see that only
by a warning about a CIGAR or tags that nobody has looked at before. For half of a surrogate pair in a character tag,
`getSAMString` gives an error, since a string of Rust cannot have it.

**Tests.** `the_text_of_a_record_has_the_fields_of_java`, `an_unsigned_array_of_floats_has_no_text`,
`a_text_writer_makes_the_calls_of_one_that_writes_each_field`, `packed_tags_have_the_text_of_the_list`

**Evidence.** 533 random BAM files with unusual and refused records were converted to SAM text and printed, with two
stringencies. In all 2,132 runs the text, the exit status and the first line of the error were those of Java.

### EQH-TEXT-FIELDS Fields of a line cut in one pass

**Java.**
- `htsjdk/samtools/SAMLineParser.java`: `SAMLineParser.parseLine:221-354`

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMLineParser.rs`: `Line::short_fields`, `Line::parse`, `Line::readData`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::take_sorted_text_tags`, `SAMRecord::for_text_line`
- `src/main/rust/htsjdk/samtools/TextTagCodec.rs`: `TextTagCodec::simple_record_tag`

**Compared with.** The path for lines of any shape, and `setAttribute` for each tag. Processors: any. Stringency: any.

**Claim.** The record, the messages and the error of a line are the same.

**Premises.**

1. `short_fields` accepts at most 24 fields, none of them empty, and no tab at the end. [branch: Line::short_fields]
2. `take_sorted_text_tags` takes tags of the types i and Z from the front while their keys increase, for a record without tags. It
   stops before the first tag that it does not know. [branch: SAMRecord::take_sorted_text_tags]
   [branch: TextTagCodec::simple_record_tag]
3. A record of `for_text_line` gets its CIGAR, bases and qualities before anybody sees it. Factories of a user get an ordinary one.
   [code: Line::parse_fields, SAMTextReader::getIterator]

**Argument.** For a line without empty fields and with less than 10,000 of them, Java's split gives the parts between the tabs. A
missing or empty field, for which there are messages, is refused by 1. A list that gets increasing keys has each new one at its end,
so a node can be linked to the last one. The tags after the first refused one go to the setter in their order. Bases that are only
A, C, G, T and N are valid, and `setReadString` changes neither letters nor characters of them.

**Limits.** None known.

**Tests.** `a_line_gives_the_record_of_its_fields`, `simple_tags_of_a_line_are_those_of_the_decoder`

### EQH-TEXT-LINES Lines of SAM text that stay as they are

**Java.**
- `htsjdk/samtools/SAMTextReader.java`: `SAMTextReader.RecordIterator.next:252-261`
- `htsjdk/samtools/SAMTextWriter.java`: `SAMTextWriter.getSAMString:182-186`

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMTextReader.rs`: `SAMTextRecordIterator::next_rendered`,
  `SAMTextRecordIterator::matches_text_prefix`
- `src/main/rust/htsjdk/samtools/SAMLineParser.rs`: `SAMLineParser::canonical_mapped_pair`, `SAMLineParser::parse_final_text`,
  `SAMLineParser::canonical_text_tail`
- `src/main/rust/htsjdk/samtools/SamReaderFactory.rs`: `FactorySamReader::try_text_sam_lines`

**Compared with.** `getSAMString` for each record of the ordinary iterator. Processors: any. Stringency: any.

**Claim.** The iterator gives the same lines, messages and errors at the same calls.

**Premises.**

1. The records come from the ordinary factory and have no source. [branch: SAMTextReader::can_render_lines]
2. The tags of a line that is kept, or whose tags are kept, are at most 13, their keys increase, none is CG, and they have the types
   i, in the spelling of Java, and Z with ASCII text that is not empty. [branch: SAMLineParser::canonical_text_tail]
3. `canonical_mapped_pair` accepts only a line that the validation has nothing against: one end of a proper pair on one reference
   of the header, on opposite strands, primary and passing the filter, both on the reference, with one M over the read, as many
   qualities as bases, valid characters, and an RG of the header or none. The numbers have the spelling of Java.
   [branch: SAMLineParser::canonical_mapped_pair] [java: htsjdk/samtools/SAMRecord.java: SAMRecord.isValid:1969-2254]
4. For the other lines the record is parsed and validated, with RG as its only tag. Its fields are compared with those of the line.
   [branch: SAMTextRecordIterator::matches_text_prefix]
5. The next line is read before a line is returned. [code: SAMTextRecordIterator::next_rendered, SAMTextRecordIterator::advance]

**Argument.** By 2 each tag has the text that the codec writes for its value, and the order is that of the list, so the tail of the
line is that of `getSAMString`. By 3 the parser finds no error in the line and reads each field to a value whose text is the field.
By 4 the validation, which asks for no tag but RG, gives the same messages as for the whole record. If all fields are equal, the line
is that of the record. Otherwise the text of the fields is made, and the tail is added. All other lines go the ordinary way.

**Limits.** None known.

**Tests.** `lines_without_records_are_those_of_the_records`, `lines_are_only_made_of_a_text_with_ordinary_records`

## Gzip input

### EQH-GZIP-PIECES Joined pieces of gzip input

**Java.**
- `htsjdk/samtools/util/FastLineReader.java`: `FastLineReader.ensureBufferNotEmpty:157-169`
- `htsjdk/tribble/readers/PositionalBufferedStream.java`: `PositionalBufferedStream.fill:130-134`
- `htsjdk/samtools/util/BufferedLineReader.java`: `BufferedLineReader.readLine:98-104`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/GzipReader.rs`: `JoinedReads::fill`
- `src/main/rust/htsjdk/samtools/util/CharacterReads.rs`: `CharacterReads::requests`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** A consumer that reads through one of these gets the same bytes as over `GZIPInputStream`, in the same order,
and then the same end or the same error. This holds for whole, cut and damaged input.

**Premises.**

1. `GzipInput` gives for the same requests the same pieces, end and errors as `GZIPInputStream`, if the source gives
   the same bytes to each request. [model: stream_buffering]
2. The source gives as many bytes as were asked for, except at its end and in front of a failure, as a file does. A
   failure behind some bytes comes with the next request. [code: Whole::read]
3. The consumer asks for more only when it has used all that it had, and always for the size of its buffer. `joined` gets
   this size. [java: htsjdk/samtools/util/FastLineReader.java: FastLineReader.ensureBufferNotEmpty:157-169]
4. Once `available()` is 0 for gzip input, it stays 0. [model: stream_buffering]
5. A reader of characters requests 8,192 bytes at a time, less the bytes that it holds of an unfinished character, until
   its buffer is full or `available()` is 0, and a failure loses what the same round has given before.
   [observed: runs of Java on traced streams]

**Argument.** The compressed data are cut into pieces of 512 bytes as in Java, by 1 and 2. This matters because a piece that
fails loses what was decoded from it for the same request. So the size of the request matters too, and by 3 `JoinedReads` asks
as the consumer does. It puts the answers one behind the other into its own buffer. If a request fails, those before it are
returned, and the error comes with the next read. By 3 that read happens when all bytes before the error are used, which is
when Java meets the error. An end is met again by the next read, because the input stays at its end.

`CharacterReads` makes the requests of 5. While `available()` is not 0, a failure discards the whole round, as in Java. After that,
by 4, each request is a round of its own, and the argument for `JoinedReads` applies to these rounds.

**Limits.**

- The warning about an end that may be a loss of data can come earlier than in a consumer that reads piece by piece.
- `peek()` at the end of a full buffer makes Java ask for fewer characters than the buffer holds. This is not modelled, so
  a header of more than 128 KiB on damaged input can lose another number of its last lines.
- A pipe that delivers less than 512 bytes at a time is read until 512 are there.

**Tests.** `text_is_read_as_by_java`, `joined_reads_lose_as_much_as_single_ones`, `a_failure_of_the_source_is_not_lost`,
`an_unfinished_character_makes_the_next_request_smaller`

**Evidence.** 60,000 commands on random FASTA, VCF, FASTQ, SAM and interval lists in gzip files of one and more members,
whole and damaged in 12 ways, and 3,089 on every cut of a small file of each kind, against Java.

## Loci

### EQH-LOCUS-PAGES Accumulated loci in pages

**Java.**
- `htsjdk/samtools/util/AbstractLocusIterator.java`: `AbstractLocusIterator.next:270-346`,
  `AbstractLocusIterator.populateCompleteQueue:453-488`, `AbstractLocusIterator.removeSkippedRegion:490-500`
- `htsjdk/samtools/util/SamLocusIterator.java`: `SamLocusIterator.prepareAccumulatorForRecord:158-177`,
  `SamLocusIterator.accumulateSamRecord:87-114`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/LocusSlots.rs`: `LocusSlots`
- `src/main/rust/htsjdk/samtools/util/AbstractLocusIterator.rs`: `Accumulation`,
  `AbstractLocusIterator::next_adjacent`, `AbstractLocusIterator::lendLocus`
- `src/main/rust/htsjdk/samtools/util/SamLocusIterator.rs`: `for_each_aligned_base`

**Compared with.** (a) Java's list `accumulator`. (b) `make_room`, which follows Java. (c) `nextLocus`. Processors: any.
Stringency: any.

**Claim.** (a) `Accumulation` behaves as Java's list of the loci from the first to the last position. A locus without
reads takes no storage. (b) `next_adjacent` returns the locus that `make_room` would return, with the same state
afterwards. If it returns none, it has changed nothing or has done one step of `make_room`. (c) `lendLocus` gives the
locus that `nextLocus` gives, until the next call.

**Premises.**

1. A locus is stored exactly if Java's `isEmpty` is false for it: whoever gets a locus from `at` or `for_each` adds a
   read or an indel to it. For a base below the quality cutoff neither gives one.
   [code: for_each_aligned_base, LocusInfo::accumulate, add_edges, CountedLocus::accumulate]
2. Every stored locus lies between `first` and `last`. `at` and `for_each` refuse other positions. `pop` and
   `remove_skipped` move `first` forward, never past a stored locus. `extend` moves it back only by one, for a read
   that begins with an insertion. `extend` and `extend_to` move `last` only forward. [code: Accumulation::extend,
   Accumulation::extend_to, Accumulation::pop, Accumulation::remove_skipped]
3. `clear` and `move_to` together set every field that `new_locus` sets. [code: LocusInfo::move_to, EdgeInfo::move_to,
   CountedLocus::move_to]
4. `stop` is the start of the waiting record, which has passed the filters of the iterator.
   [code: AbstractLocusIterator::place]
5. The caller does not change the options of the iterator after the first locus. [assumed: the limits say what
   happens otherwise]
6. Java's list has one locus for every position, in order, modulo 2^32: `prepareAccumulatorForRecord` appends loci up
   to the end of the read, and `EdgeReadIterator` goes on from the last one. `first` and `last` are `i64` and do not
   wrap. Their low 32 bits are Java's positions, and `last - first + 1` is the size of the list.
   [code: Accumulation::extend, Accumulation::extend_to]

**Argument.** (a) By 6 the index of a locus in Java's list is its distance from `first`. `slots` finds the page of a position by its distance from the first page, and the slot by the rest.
Pages are added at either end. They leave the queue only when `first` is behind them, and by 2 they are empty then.
`next_occupied` visits all slots in order, and passes over a page only if it was never made. So by 1 `remove_skipped`
finds the first locus that is not empty, or the stop if that comes before it, like the loop of `removeSkippedRegion`.
(b) Under its conditions the first locus is stored, so `remove_skipped` does nothing. It directly follows the position
returned last, so `next_uncovered` returns none and changes nothing. It lies more than one position before the waiting
record, so the loop of `make_room` would not end. What is left of `emit_before` is `pop_locus`, which both call.
(c) A lent locus is cleared when the loan ends. By 3 it equals a new one when it is used again.

**Limits.** Java allocates a list for every position of a skipped region and can run out of memory there. If premise 5
is false, Java tests the waiting record again with the new options before it returns the next locus. Here that comes
after the loci that lie before the record.

**Tests.** `loci_are_those_of_htsjdk`, `loci_go_on_behind_the_largest_position`

**Evidence.** Three programs that read loci, one of them with indels, against Java: reads that end, skip, delete or
insert at the borders of the pages, skips of up to 10 million positions, and random input that is sorted, partly sorted
or damaged. In six runs Java ran out of memory with a heap of 2 GB. For 800 files with reads near the largest position,
both iterators gave the loci or the error of HTSJDK.

### EQH-LOCUS-COUNTER Reads counted in place of a list

**Java.**
- `htsjdk/samtools/util/AbstractLocusIterator.java`: `AbstractLocusIterator.next:270-346`,
  `AbstractLocusIterator.surpassedAccumulationThreshold:363-374`
- `htsjdk/samtools/util/SamLocusIterator.java`: `SamLocusIterator.accumulateSamRecord:87-114`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/CountingLocusIterator.rs`: `LocusCounter`, `CountedLocus`

**Compared with.** `SamLocusIterator` of this library without indels, which follows Java. Processors: any.
Stringency: any.

**Claim.** With the same input and options, `CountingLocusIterator` reads the same records and returns the same
positions. With direct callbacks it calls the counter for a base exactly where `SamLocusIterator` adds this base to the list of its position,
in the same order. `size` is the length of that list. `first` is a position from which on none has been returned since
the accumulator was last empty. It is `None` if the accumulator is empty.

**Premises.**

1. Both iterators run the code of `AbstractLocusIterator` and `for_each_aligned_base`. They differ in what a locus
   holds. [code: LocusInfo::accumulate, CountedLocus::accumulate]
2. That code asks a locus only for its position and for the number of its reads. [type: LocusModel]
3. Indels cannot be switched on. [error: AbstractLocusIterator::setIncludeIndels]
4. Without indels loci leave the accumulator only at its head, and nothing moves the head back.
   [code: Accumulation::extend, Accumulation::pop, Accumulation::remove_skipped]

**Argument.** By 1 and 2 the loops take the same branches, because the number of reads is the same after each base. The
limit for the reads of a locus leaves out whole records, before `accumulate` in both. `accumulate` asks for `first` before
it adds the positions of its record, so by 4 it is the head of what is still to be returned.

**Limits.** Input that is not sorted can reach a position a second time, after the accumulator was empty. Java then has
a new locus. A counter that keeps something about earlier records has to forget it when `first` is `None`.

**Tests.** `loci_are_those_of_htsjdk`

**Evidence.** The comparisons for EQH-LOCUS-PAGES, with the program that counts coverage.

## Kernels

### EQH-BASE-MASKS Table of IUPAC codes

**Java.**
- `htsjdk/samtools/util/SequenceUtil.java`: `SequenceUtil.basesEqual:144-152`,
  `SequenceUtil.readBaseMatchesRefBaseWithAmbiguity:164-173`, `SequenceUtil.isIUPAC:206-211`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/SequenceUtil.rs`: `MASKS`, `iupac_mask`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** The three methods return Java's result for all bytes.

**Premises.**

1. `MASKS[b] == iupac_mask(b)` for all bytes, since the table is filled from that function at compile time.
   [code: MASKS] [test: the_table_holds_the_mask_of_every_byte]
2. `iupac_mask` gives the value of Java's table `bases` for every byte below 127. [java: htsjdk/samtools/util/SequenceUtil.java: SequenceUtil#bases:96]

**Argument.** Java returns false for a byte outside 0 to 126, and otherwise compares the entries of its table. The
functions here do the same with the mask. Equal masks mean the same code in upper or lower case, or two
bytes that are no codes, or `n` and `.`.

**Limits.** None.

**Tests.** `the_table_holds_the_mask_of_every_byte`

### EQH-MISMATCH-RUNS Runs of equal bases

**Java.**
- `htsjdk/samtools/util/SequenceUtil.java`: `SequenceUtil.countMismatches:498-529`,
  `SequenceUtil.sumQualitiesOfMismatches:579-617`, `SequenceUtil.calculateSamNmTag:675-687`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/SequenceUtil.rs`: `equal_run`, `mismatch_score`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** `mismatch_score` returns the sum or the error of Java's loop over the bases.

**Premises.**

1. 16 bases are skipped only if they exist in the read and in the reference, have equal bytes and are below
   127. [branch: equal_run]
2. Each of the four comparisons holds for two equal bytes below 127. [entry: EQH-BASE-MASKS]
   [java: htsjdk/samtools/util/SequenceUtil.java: SequenceUtil.countMismatches:498-529]

**Argument.** For a pair of equal bytes the loop adds nothing. By 1 none of its accesses can fail for the skipped
bases. A quality is read only for a mismatch. All other bases go through the loop.

**Limits.** None.

**Tests.** `skipped_runs_have_no_mismatch_and_no_failure`

### EQH-OVERLAP-WALK Walk over the overlapping intervals

**Java.**
- `htsjdk/samtools/util/IntervalTree.java`: `IntervalTree.overlappers:354-356`, `IntervalTree.minOverlapper:252-282`,
  `Node.getNextOverlapper:623-638`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/IntervalTree.rs`: `NodeData::visit_overlappers`,
  `IntervalTree::for_each_overlapper`, `IntervalTree::has_overlapper`

**Compared with.** `overlappers` and `minOverlapper` of this library, which follow Java. Processors: any.
Stringency: any.

**Claim.** `for_each_overlapper` visits the nodes that `overlappers` yields, in the same order. `has_overlapper`
is true exactly if `minOverlapper` finds a node.

**Premises.**

1. The nodes are in the order of their keys, start before end, and `max_end` is the largest end in the subtree
   of a node. `put` and `remove` keep both. [code: IntervalTree::put, IntervalTree::remove, IntervalTreeNode::refresh]
2. The callback does not change the tree. [assumed: the callers are `OverlapDetector` only]

**Argument.** The walk goes through the tree in the order of the keys. It leaves out a subtree if its `max_end` lies
before the query, and all nodes to the right of one that starts behind the query: these have no overlap.

**Limits.** None.

**Tests.** `a_walk_without_handles_finds_the_overlappers_in_their_order`

### EQH-OVERLAP-DETECTOR Overlaps without a set

**Java.**
- `htsjdk/samtools/util/OverlapDetector.java`: `OverlapDetector.getOverlaps:179-202`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/OverlapDetector.rs`: `OverlapDetector::for_each_overlap`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** `for_each_overlap` passes the elements of the set that `getOverlaps` returns, range by range in the
order of the tree.

**Premises.**

1. The walk visits the nodes of `overlappers` in their order. [entry: EQH-OVERLAP-WALK]

**Argument.** `getOverlaps` adds the objects of these nodes to a set. This function passes them on one by one, after
the same test of the buffered range.

**Limits.** An object stored with several ranges can come more than once. The order of Java's set is not modelled.

**Tests.** `each_overlapping_range_passes_its_objects`

### EQH-INTERVAL-MASK Intervals in place of a bit set

**Java.**
- `htsjdk/samtools/util/IntervalListReferenceSequenceMask.java`: `IntervalListReferenceSequenceMask.get:66-69`,
  `IntervalListReferenceSequenceMask.nextPosition:77-81`, `IntervalListReferenceSequenceMask.ensureSequenceLoaded:83-104`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/IntervalListReferenceSequenceMask.rs`: `IntervalListReferenceSequenceMask`,
  `IntervalListReferenceSequenceMask::locate`, `IntervalListReferenceSequenceMask::ensure_loaded`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** `get` and `nextPosition` return what Java's bit set returns, for queries in any order on a sequence.

**Premises.**

1. The intervals of a sequence are sorted by start and disjoint, because they come from `uniqued()`.
   [code: IntervalListReferenceSequenceMask::new]
2. No interval ends more than one position before its start. [error: IntervalListReferenceSequenceMask::ensure_loaded]

**Argument.** `locate` gives the number of intervals that end before a position. By 1 and 2 their ends ascend, so only
one index has the property that `locate` tests. It tries its last result and the next index before it
searches. The bit of a position is set exactly if the interval at this index has begun. `ensure_loaded` returns
the errors of `BitSet.set` for the same intervals.

**Limits.** None.

**Tests.** `answers_do_not_depend_on_the_order_of_the_queries`

### EQH-DUPLICATE-KEYS Keys kept in an array

**Java.**
- `htsjdk/samtools/SAMRecordDuplicateComparator.java`: `SAMRecordDuplicateComparator.populateTransientAttributes:104-113`

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMRecordDuplicateComparator.rs`: `State::cache`, `Attr`, `SAMRecordDuplicateComparator::keys_for`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::duplicate_keys`, `SAMRecord::init_duplicate_keys`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** The comparator reads the values that Java's reads from the transient attributes of the record, also after a
failure in the middle of `populateTransientAttributes`.

**Premises.**

1. The three values live as long as the transient attributes, are shared by the same copies of a record, and no
   setter removes them. [code: SAMRecord::duplicate_keys, SAMRecord::init_duplicate_keys]
2. An ID from the initial headers is immutable. Extra names are assigned under the comparator
   lock from a copy of the same initial table. [code: State::populate, SAMRecordDuplicateComparator::keys_for]

**Argument.** Only this comparator owns the three private attributes. A failed group lookup
returns its error before installing any value. Once the library is known the initializer fills
the read and mate positions in that order. Even on error it publishes exactly the successful
prefix and returns the error to that first caller. A later comparison sees the library and
uses the same prefix without retrying. Reading a published array is independent of the
mutable score and other transient attributes. The two inputs are still visited left to right.
Looking up a known ID without the lock cannot change any assignment. A first CIGAR decode
and dynamic ID assignment still use the lock.

**Limits.** As before, simultaneous independent callers discovering new libraries rely on
the order of lock acquisition. Duplicate iterator records come from the supplied header.

**Tests.** `a_record_keeps_its_keys_like_transient_attributes`,
`a_record_keeps_the_library_number_of_its_first_comparator`,
`only_the_first_comparison_reports_a_missing_mate_cigar`

## Variants

These comparisons assume that callers leave shared allele constants at their original values and
do not edit allele arrays or genotype maps during encoding. A compact record can retain the original
text of a base after an edit to its singleton. A BCF genotype can retain an allele index that an
edit to the record's alleles has made ambiguous.

### EQH-INFO-TEXT INFO fields kept as text

**Java.**
- `htsjdk/variant/vcf/AbstractVCFCodec.java`: `AbstractVCFCodec.parseInfo:514-574`
- `htsjdk/variant/vcf/VCFEncoder.java`: `VCFEncoder.formatVCFField:232-258`

**Rust.**
- `src/main/rust/htsjdk/variant/variantcontext/VariantAttributes.rs`: `VariantAttributes`, `Slot`, `Field`,
  `Field::split`, `Entries::find`, `Entries::put`, `Store::find`, `Entry::stored`, `VariantAttributes::stored`
- `src/main/rust/htsjdk/variant/vcf/AbstractVCFCodec.rs`: `AbstractVCFCodec::parse_info`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** (a) For a field that `parse_info` accepts, each method of `VariantAttributes` returns what it would return
for the map that Java's `parseInfo` builds, with the same names in the same order of insertion.
(b) `VCFEncoder` writes for each value that has not been replaced the text that `formatVCFField` gives for its Java
value. It does not matter whether something has read the value.

**Premises.**

1. The text of the field does not change. It is an immutable copy of the column. [type: Field]
2. A value is kept as text only if the text is not empty, is not `0`, and has no escapes: the version is below 4.3
   or the field has no `%`. Every other value is made when the field is split. [branch: Field::split]
3. `Field::split` is a function of the text, the INFO types and the version. So `stored`, which splits an unsplit
   field for one pass and drops the result, sees the entries of any later split. [code: Field::split]
4. `parse_info` reports every error that Java reports for the column: an empty one, and one with white space.
   Splitting and copying can't fail, so doing it later can't move an error. [error: AbstractVCFCodec::parse_info]
5. The types of the INFO lines are those of the header at the time of decoding. [code: AbstractVCFCodec::parse_info]

**Argument.**

- (a) For such a text `t` Java stores the list of the parts of `t` between commas if there is a comma, and `t`
  itself otherwise. `read` makes the same value on first use and keeps it. The other cases of Java, an absent
  flag for `0`, the constant for a missing value in place of an empty one, and `true` for a flag, are excluded
  by premise 2. This constant is `Missing`. It equals the text `.`, but the getters with a default tell them
  apart. `put` replaces the value of a known name and keeps its place, as `HashMap.put` keeps the entry.
  `find` compares names. In a wide map it starts with a hash, but accepts an entry only if the name is equal,
  and compares all names if a hash belongs to another name. As long as the field is not split, a name that
  does not occur anywhere in the text is absent, because the name of each entry is a part of the text. Copies
  share their entries until one of them changes, and then it has its own.
- *Threads.* The entries and each value are made at most once (`OnceLock`), and every thread sees the same ones.
  A change needs the only reference to the entries (`Arc::make_mut`), so no other thread reads what changes.
- (b) `Entry::stored` gives the text for every `Slot::Text`, and a slot stays one until `put` replaces it.
  `formatVCFField` joins the parts of a list of strings with commas, which gives `t` again, including empty parts
  at the end. A string is written as it is.

**Limits.** An INFO column of 4 GiB or more ends the program. A Java string can't be so long. Java prints a message
about a field without a value in its debug mode, which has no counterpart.

**Tests.** `an_info_column_is_the_map_of_its_values`

**Evidence.** Random lines with escapes, repeated names, flags, empty values, other scripts and up to 145 fields were
read by this code and by an earlier one that made all values at once. They were compared in every getter, in
the encoder, after full decoding, after a pass through the sort codec and after edits. 572,916 commands on random
VCF files were compared with Java.

### EQH-INFO-BCF INFO texts in BCF files

**Java.**
- `htsjdk/variant/variantcontext/VariantContext.java`: `VariantContext.fullyDecodeAttributes:1737-1767`,
  `VariantContext.decodeValue:1769-1792`, `VariantContext.decodeOne:1794-1821`
- `htsjdk/variant/variantcontext/writer/BCF2FieldEncoder.java`: `StringOrCharacter.encodeValue:278-282`,
  `StringOrCharacter.javaStringToBCF2String:316-326`
- `htsjdk/variant/bcf2/BCF2Utils.java`: `BCF2Utils.collapseStringList:139-152`

**Rust.**
- `src/main/rust/htsjdk/variant/variantcontext/VariantContext.rs`: `VariantContext::decode_attributes`
- `src/main/rust/htsjdk/variant/variantcontext/writer/BCF2FieldEncoder.rs`: `BCF2FieldEncoder::encode_site_text`
- `src/main/rust/htsjdk/variant/variantcontext/writer/BCF2FieldWriter.rs`: `BCF2FieldWriter::site`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** (a) `decode_attributes` returns the map of `fullyDecodeAttributes`, although it keeps the entry of a value
of type String or Character that is still text. (b) The encoder writes for such an entry the bytes that Java
writes for its value. In both cases it does not matter whether something has read the value.

**Premises.**

1. The entry is kept only if the field is not `PL`, no caller has given an array for it, and no part of the text is
   `.`. [branch: VariantContext::decode_attributes]
2. The number of parts is compared with the header at the same place in the sequence of the checks.
   [code: VariantContext::decode_attributes]
3. A text stands for the list of its parts, or for itself. [entry: EQH-INFO-TEXT]

**Argument.**

- (a) For these types `decodeOne` returns null for `.` and the part itself otherwise. So the decoded value is a list
  of the parts, or the text itself without a comma. That is the value that the text stands for.
- (b) For a list Java writes a comma before each part, which gives a comma and then the text. A text without a comma
  is written as it is. The length is that of the Java string in both.

**Limits.** If several FORMAT fields of one genotype are undeclared or can't be decoded, the error of a full decoding
can name another of them than Java's. HTSJDK goes through the attributes of a genotype in the order of a
`HashMap` whose history is not modelled here.

**Tests.** `info_texts_are_decoded_and_written_like_values`

**Evidence.** Random records written as BCF by this code and by an earlier one that decoded every value. 60,557
commands on random files, most with BCF output, were compared with Java: values missing, cut short or out of
range, up to 150 INFO fields, and scripts that read a value before it is written.

### EQH-INFO-ORDER Order of INFO names

**Java.**
- `htsjdk/variant/variantcontext/VariantContextBuilder.java`: `VariantContextBuilder.attributes:269-274`,
  `VariantContextBuilder.putAttributes:289-298`, `VariantContextBuilder.attribute:306-310`,
  `VariantContextBuilder.rmAttribute:318-322`, `VariantContextBuilder.makeAttributesModifiable:340-351`

**Rust.**
- `src/main/rust/htsjdk/variant/variantcontext/InfoOrder.rs`: `InfoOrder`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** `InfoOrder::list` returns the names in the order in which the `HashMap` behind Java's `getAttributes()`
yields its keys, after the same calls of `put`, `remove`, `putAll` and the copy constructor in the same sequence.
When it is called has no effect.

**Premises.**

1. `java_behavior::hash_map` yields the keys as `java.util.HashMap` does after the same calls. [model: hash_map]
2. `InfoOrder` records every call of HTSJDK on the maps of a builder that can change the order: how the codec filled
   its map, each copy, and each `put`, `putAll`, `remove` and `clear`. A `put` for a name that the map has and a
   `remove` for one that it has not change nothing. [code: VariantContextBuilder]
3. The attribute map holds its names in the order of the insertions until `edit` has kept a copy of them.
   [code: InfoOrder::edit]

**Argument.** `list` makes the recorded calls on the model and returns its order, so the time of the question has no
effect. If the order is known when a builder copies the map, it replaces the calls before: a copy depends only on
the order and the number of the entries of its source. `recall` returns an order found before only for the same
names in the same order after the same calls.

**Limits.** The names of a map that a program hands to a builder count as put one by one into a new `HashMap` in the
order of the map. The order can be seen in script filters, in BCF files, in the first error of a full decoding and
in the first error of `VCFEncoder`.

**Tests.** `an_evaluated_order_continues_like_an_open_one`, `colliding_names_enlarge_the_table`,
`info_names_have_the_order_of_a_hash_map`, `many_names_of_one_bucket_have_the_order_of_a_hash_map`,
`shared_maps_have_the_order_of_a_hash_map`, `repeated_names_in_bcf_have_the_order_of_a_hash_map`

**Evidence.** 200,000 random sequences of builder calls, among them names with equal hash codes and maps of 300 names,
gave the same 329,788 orders as Java.

### EQH-VCF-AHEAD Ordered decoding of whole VCF scans

**Java.** None. The additional streaming cursor is an implementation of the ordinary iterator.

**Rust.**
- `src/main/rust/htsjdk/samtools/util/Parallelism.rs`: `in_job`, `one_cache`, `cpus_share_a_cache`
- `src/main/rust/htsjdk/tribble/LinesAhead.rs`: `usable`, `Start`, `LinesAhead`, `Batches`, `Decoded`, `Returned`, `LinesAhead::read`, `LinesAhead::next`
- `src/main/rust/htsjdk/tribble/TabixFeatureReader.rs`: `TabixFeatureReader::scan`, `TabixFeatureReader::streamingIterator`, `TabixFeatureIterator::readNextRecord`,
  `TabixFeatureIterator::readAhead`
- `src/main/rust/htsjdk/tribble/TribbleIndexedFeatureReader.rs`: `TribbleIndexedFeatureReader::scan`, `TribbleIndexedFeatureReader::streamingIterator`, `TribbleFeatureIterator::readNextRecord`,
  `TribbleFeatureIterator::readAhead`
- `src/main/rust/htsjdk/variant/vcf/VCFFileReader.rs`: `VCFFileReader::streamingIterator`
- `src/main/rust/htsjdk/variant/vcf/AbstractVCFCodec.rs`: `AbstractVCFCodec::can_decode_ahead`, `AbstractVCFCodec::records_ahead`, `AbstractVCFCodec::record`, `Ahead`, `Ahead::job`,
  `Ahead::pass`
- `src/main/rust/htsjdk/variant/variantcontext/VariantContextBuilder.rs`: `VariantContextBuilder::make_ahead`
- `src/main/rust/htsjdk/variant/variantcontext/CommonInfo.rs`: `CommonInfo::assign_identity`
- `src/main/rust/htsjdk/variant/variantcontext/VariantContext.rs`: `VariantContext::accept_record`, `VariantContext::keep`
- `src/main/rust/htsjdk/variant/variantcontext/GenotypesContext.rs`: `GenotypesContext::keep_batch_input`

**Compared with.** This library's ordinary VCF iterator. Processors: any. Stringency: any.

**Claim.** For the same calls on the records, the iterator returns the same ordered prefix, including lazy
genotype data, then the same end or first error with its position and message. An early close exposes no
error of a later record. Opening a reader and reading a query submit no work to the pool.

**Premises.**

1. The input is a stable regular file. [branch: Start::for_file] [assumed: contents do not change during a scan]
2. Only whole scans with the VCF codec and sorted sample names use jobs. The widths of the shared split
   buffers are fixed by the time a job uses them. [branch: AbstractVCFCodec::can_decode_ahead,
   AbstractVCFCodec::records_ahead, ParserState::for_a_job]
3. The input has no warning to register during a speculative refill. The general gzip reader, which can
   warn on a short header, stays on the ordinary path. [branch: TribbleIndexedFeatureReader::streamingIterator]
4. BGZF blocks, INFO entries and job results retain their order and values. [entry: EQH-BLOCKS-AHEAD,
   EQH-INFO-TEXT, EQH-POOL]
5. The number of threads and the layout of the caches only decide whether a scan decodes ahead or
   takes the ordinary path. The answer is the same for the whole process. [branch: Start::for_file,
   one_cache]
6. The scan has the codec for itself. A clone of the codec shares only the parser state with it, and of what
   a job copies from there, a clone can change only the header, its version and what follows from them. Each
   change has a number of its own. Genotypes decoded under another number than that of their first access are
   decoded again. [type: TribbleFeatureIterator, TabixFeatureIterator] [code: AbstractVCFCodec::setVCFHeader]
   [branch: AbstractVCFCodec::record]

**Argument.** The caller takes bytes from the same refills as the line reader, including its buffered prefix
and the line already fetched by a peeking source. A cut follows a terminator. A CR at a cut consumes a
following LF once. The unfinished suffix begins the next batch. At EOF it is a line if nonempty, while a
read failure discards it. The peeking iterator reads the next line before returning the current one. If that
read fails, the last complete line is lost as well. Testing the last line with the following batch or end
known implements this rule even at a cut. The feature iterators keep their own one-record lookahead.

Each job applies the same record builder to complete columns with private scratch. A successful result uses
no line number. Only the caller assigns the diagnostic identity, advances the line counter and remembers the
contig and last columns. The ordinary decoder keeps
the same complete line in a reusable string. In either case the fixed width gives the same columns when
they are materialized before a partial split or a diagnostic needs them.
Comments, partial columns and failed records go through the ordinary decoder at their turn. INFO splitting
fills the same cache. Prepared genotype calls use the sample lookup of a header with a number and this record's alleles. Only
successes are saved. After a batch whose records mostly come from the ordinary decoder, the next 256
batches don't become jobs. They come after the jobs that were already queued, and before every later one.
The pending lock lets the first access consume a success once, and failed attempts use
the live parser including its then current line number. Until success the raw text remains accessible.

A batch holds additional references to immutable data and to the same lazy context. Releasing these references
on a later job cannot invalidate a record still owned by a caller. Neither acquiring a scan place nor returning
references waits for a job. Jobs never take another pool result. A cursor opened in a job uses the synchronous
path, including when the job runs on a thread helping the pool.

**Limits.** A scan decodes ahead only if all CPUs of the affinity mask share one L3 cache. Threads with
different caches exchange the many small objects of a record so slowly that up to 4.6 times the CPU
time saved 3 to 10% of the time. So a large machine without a mask, a quota without a mask, and a system
that doesn't show its caches in `/proc` and `/sys` keep the ordinary path. A virtual machine can report
a common cache that it doesn't have. Then a scan can be slower, with the same records.
The rule doesn't see other load either. A container or an affinity mask can give CPUs of one L3 cache
whose cores are busy with the other hardware thread, or both threads of the same cores. Then a scan that
decodes ahead can gain less or lose time, with the same records.
Read offsets, allocation lifetimes and the thread doing a release can differ. At most two scans
hold places. Each queues at most six batches and scavenges returned references beyond twice the thread
count (at most sixteen batches) when starting a job. A long line can exceed a batch, so the reader stops prefetch
when it has a partial batch of that size and completes the line on demand. Very wide headers and dense batches
skip speculative record construction. Memory retained by consumers that save records depends on those consumers.

**Tests.** `the_same_records_and_errors_as_line_by_line`, `dropping_a_scan_with_pending_jobs`,
`the_pool_pauses_while_its_records_are_uncertain`,
`deferred_genotype_and_record_errors_keep_their_positions`, `two_scans_query_early_drop_and_pool_reader`,
`partial_split_keeps_the_other_fields_for_lazy_errors`,
`a_header_set_by_a_clone_counts_for_genotypes_decoded_ahead`.

### EQH-BCF-READ Checked INFO and ordered BCF records

**Java.**
- `htsjdk/variant/bcf2/BCF2Codec.java`: `BCF2Codec.decode:120-138`, `BCF2Codec.decodeInfo:399-414`
- `htsjdk/variant/bcf2/BCF2LazyGenotypesDecoder.java`: `BCF2LazyGenotypesDecoder.parse:67-102`

**Rust.**
- `src/main/rust/htsjdk/variant/bcf2/BCF2Codec.rs`: `Field`, `CheckedInfo::check`, `CheckedInfo::visit`,
  `BCF2Codec::decode_blocks`, `BCF2Codec::read_site`, `BCF2Codec::decode_site`, `Needed`, `Ahead`
- `src/main/rust/htsjdk/variant/bcf2/BCF2LazyGenotypesDecoder.rs`: `BCF2LazyGenotypesDecoder::bounded`
- `src/main/rust/htsjdk/variant/variantcontext/VariantAttributes.rs`: `Source`, `Strings`

**Compared with.** The ordinary BCF iterator of this library with eager INFO decoding.
Processors: any. Stringency: any.

**Claim.** For the same input and sequence of accesses the caller sees the same ordered records,
INFO types and values, lazy genotype state and first error, including the record number and position.
No query or scan opened inside a pool job requires another pool job.

**Premises.**

1. The header, dictionary and sample offsets used for a record remain fixed. Each record keeps those of the
   codec that decoded it, also on the ordinary path. A scan has its codec for itself, and the codec can't be
   cloned. [type: BCF2Codec, TribbleFeatureIterator]
2. Only complete fields with known keys, metadata and unambiguous lengths, without END, can be
   deferred. [branch: CheckedInfo::check] Other fields go through the eager decoder.
3. Jobs use complete frames already buffered in a regular file scan, with sorted samples and
   bounded expansion. [branch: Start::for_file, one_cache, BCF2Codec::canDecodeAhead, Ahead::lengths,
   Ahead::bounded, BCF2LazyGenotypesDecoder::bounded]
4. Batch results preserve submission order. [entry: EQH-POOL, EQH-VCF-AHEAD]

**Argument.** A dictionary number identifies the same key and the same FORMAT-first metadata
lookup throughout the scan. An absent declaration remains distinct from a non-flag. A checked key
or extended count is one nonnegative signed integer, excluding every missing sentinel. Each value
has a known width and enough bytes for all elements. Numeric values, including missing elements,
have no further parsing failure. Character decoding replaces invalid sequences, stops at NUL, and
only splits a nonempty string beginning with a comma. Thus the check proves success before reading
genotypes. Any uncertainty restarts the ordinary loop from its original position, with lookup before
value decoding and metadata validation after it. This preserves failures even for unused INFO.

On demand the same typed decoder and flag override reconstruct entries in insertion order. Repeated
keys replace their values in place. A valid UTF-8 collapsed list without NUL or trailing comma and
with at least two parts stores the text after the leading comma. Splitting this text yields the same
strings, including internal empty parts. Joining them restores the text for VCF, and prefixing the
comma restores the BCF spelling. Other forms take the ordinary conversion path.

The sum of both block lengths and the eight prefix bytes is the exact distance to the next frame.
Queued frames cover a prefix of the current unread buffer. A delivered success consumes just its
frame and advances the live codec's number, position and diagnostic identity once. An uncertain or
failed result leaves the bytes and live state untouched for ordinary decoding. No job refills the
stream. A frame spanning refills runs synchronously. The feature iterator still performs its original
one-record lookahead, and it ends at the first error. Successful genotype predictions retain raw data until the pending lock
publishes the decoded calls. Failed predictions leave the ordinary retryable parser in place.
A job also reads the INFO of a checked record if the caller has read that of most earlier records. The
values are the ones that the first access would compute, and computing them cannot fail.

**Limits.** Allocation lifetimes and the thread doing a release can differ. The shared scan limit
and return queue of EQH-VCF-AHEAD apply. Each BCF job takes up to 64 records, stops adding frames
at 32 KiB, and accepts no frame larger than 8 KiB. INFO above 64 KiB uses the eager loop. A
malformed allele or span that could expand a diagnostic is left to the caller. If most frames of a
batch are left to it, the next 256 times 64 are, too. The first 100 records decide whether jobs read INFO
and genotypes. They decode at most 12 short genotype fields in 1,024 bytes. Records saved by
consumers may outlive the queue. BCF is decoded ahead under the same condition as VCF: all usable CPUs
share one L3 cache. This claim excludes
resource exhaustion, process-specific object identities and changes to a file during a scan.

**Tests.** `unused_info_is_checked_before_the_next_block`,
`info_type_precedes_missing_metadata_and_truncated_genotypes`,
`pool_decodes_bcf_but_keeps_genotypes_lazy`, `checked_info_values_match_the_typed_decoder`,
`nested_scan_stays_synchronous_and_failed_frame_is_replayed`, `the_pool_decodes_what_the_caller_needed`.

### EQH-VCF-COLUMNS Columns written by VCFEncoder

**Java.**
- `htsjdk/variant/vcf/VCFEncoder.java`: `VCFEncoder.write:104-190`, `VCFEncoder.writeInfoString:427-453`,
  `VCFEncoder.appendGenotypeData:326-406`

**Rust.**
- `src/main/rust/htsjdk/variant/vcf/VCFEncoder.rs`: `VCFEncoder::write_info`, `VCFEncoder::info_lines`,
  `VCFEncoder::first_info_error`, `VCFEncoder::append_genotype_data`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** For each record the encoder writes the text that `VCFEncoder.write` writes, or the same part of it followed
by the same exception.

**Premises.**

1. The header of an encoder does not change, except through `setVCFHeader`, which drops the names taken from it.
   [code: VCFEncoder::setVCFHeader]
2. The names of an attribute map are different. [entry: EQH-INFO-TEXT]
3. `genotypes_in_order_of` returns the genotypes only if each stands at the place of its sample and the look-up by
   name would find it there: the look-up came from the header, or it does not exist yet and would be made from
   these genotypes. [branch: VariantContext::genotypes_in_order_of]
4. `info_order` is the order of Java's map. [entry: EQH-INFO-ORDER]

**Argument.**

- INFO: Java looks at the fields in the order of a `HashMap`, stops at the first that is not in the header or can't be
  formatted, and writes the others from a `TreeMap`. Here they are looked at in the order of the attribute map.
  Without a failure the order has no effect, because each field is formatted by itself. After a failure
  `first_info_error` looks at them in the order of the record's `HashMap` and returns the first error. Nothing of the
  column has been written then. The last sort compares the places of the names in the sorted header. If a name is
  not in the header, it compares the names. Both are the order of `String.compareTo`.
- FORMAT: the fields of a sample after GT are collected in one text. Its length after the last value that is not
  missing is where Java's list ends after the missing values at its end are removed. A failure returns before the
  text is written, so GT is the last thing written, as in Java. For DP and GQ the encoder reads the scalar
  from the same accessor that fills the one-element array. Only -1 means missing there. GQ is already capped.
  For values from 0 through 99 the encoder writes the tens digit if nonzero and then the units digit.

**Limits.** Those of EQH-INFO-ORDER, for the name in the message if several INFO fields fail.
This comparison covers the encoder. The native record codec reports write failures to its caller.
The optional `VCFRecordCodec::javaOutput` view records a sink failure in `hadOutputError` and
continues writing as the Java codec does. Both paths return encoder errors.

**Tests.** `columns_are_written_like_by_the_loops_of_java`,
`decoded_integer_columns_keep_missing_values_and_cap_genotype_quality`

**Evidence.** Random records with undeclared names, broken values and both settings of each option, against an earlier
code that followed Java's loops, and records with 1 to 7 undeclared INFO names against Java.

### EQH-SITE-READER Places and types of variants

**Java.**
- `htsjdk/variant/vcf/AbstractVCFCodec.java`: `AbstractVCFCodec.decodeLine:375-396`

**Rust.**
- `src/main/rust/htsjdk/variant/vcf/AbstractVCFCodec.rs`: `AbstractVCFCodec::plain_site`
- `src/main/rust/htsjdk/variant/vcf/VCFSiteReader.rs`: `VCFSiteReader`, `SiteCodec`, `VariantSite`

**Compared with.** `VCFFileReader` of this library, which follows Java. Processors: any. Stringency: any.

**Claim.** A pass over a `VCFSiteReader` made by `new` gives the contig, start, end and type of each record that a pass
over a `VCFFileReader` gives, in the same order, and fails at the same record with the same error. The readers of
`VCFFileReader::openSites` have the same type with other records. EQH-VCF-COPY is about them.

**Premises.**

1. Both use the same Tribble reader, which reads one record ahead and builds its messages from the last record's
   place, the file name and the error of the codec. [code: VCFSiteReader::new]
2. `plain_site` returns a site only if `decode` would return a record for the line. If it returns nothing, it has
   changed nothing, and `decode` gets the line. If it returns a site, it has counted the line, but the codec still holds
   the columns of an earlier one. HTSJDK prints them in errors of genotypes that are decoded late. Nothing can ask
   for these: `SiteCodec` is private and hands out no record. [branch: AbstractVCFCodec::plain_site] [type: VariantSite]

**Argument.** `decode` can fail for a line by the number of columns, the position, an empty ID, the alleles, the
quality, the filters, the INFO column, the END value, the checks of `VariantContextBuilder.make`, and genotypes that it
can't defer. `plain_site` asks for a form of each column that passes:

- 8 or 9 columns, in a codec for VCF 4 that has read a line with `decode` before, because the first line fixes the
  number of columns,
- a contig that is not empty, does not start with `#` and equals that of the last line that `decode` has read,
- a position of up to nine digits, and an ID that is not empty,
- bases A, C, G, T and N in upper case, and alleles that differ,
- a quality of at most 18 characters, which are digits with at most one point inside, or `.`,
- the filter `.` or `PASS`,
- an INFO column that is not empty and has no white space and not the text END,
- samples in sorted order, whose genotypes `decode` defers.

Without END the record ends with its reference allele, which is also what `make` checks. The type follows from the
lengths of the alleles in `type_of`, which both forms call. The line number for later messages goes up by one in both.

**Limits.** The caller gets nothing else of a record. The reader is for VCF text in a regular file, without a query.

**Tests.** `sites_are_those_of_the_records`

**Evidence.** 90,000 random files of mostly valid lines, each column with a chance of an unusual or wrong value, read
by the full reader and by the site reader.

### EQH-BCF-CALLS Genotypes of BCF written as text

**Java.**
- `htsjdk/variant/vcf/VCFEncoder.java`: `VCFEncoder.write:104-190`, `VCFEncoder.appendGenotypeData:326-406`
- `htsjdk/variant/variantcontext/VariantContext.java`: `VariantContext.calcVCFGenotypeKeys:274-315`
- `htsjdk/variant/bcf2/BCF2LazyGenotypesDecoder.java`: `BCF2LazyGenotypesDecoder.parse:67-102`
- `htsjdk/variant/bcf2/BCF2GenotypeFieldDecoders.java`: `BCF2GenotypeFieldDecoders`

**Rust.**
- `src/main/rust/htsjdk/variant/bcf2/BCF2Codec.rs`: `transfer::text::Columns`
- `src/main/rust/htsjdk/variant/vcf/VCFEncoder.rs`: `VCFEncoder::binary_calls`

**Compared with.** `VCFEncoder` of this library after `decode` of the genotypes. Processors: any. Stringency: any.

**Claim.** If `binary_calls` returns text, the encoder writes the same FORMAT and sample columns for the decoded genotypes, and
decoding them has no error. If it returns nothing, nothing has been written, and the encoder decodes them. The record keeps
its undecoded genotypes in the first case.

**Premises.**

1. Nobody has decoded the genotypes, so the block of the file is what the decoder would get.
   [branch: VCFEncoder::binary_calls]
2. The header of the block and that of the encoder have the same samples, whose names increase in Java's order. So the
   columns have the order of the block, and no name stands for two samples. [branch: transfer::text::Columns::new]
3. The encoder's header declares each key of the block. The keys are ASCII and not FT or GL.
   [branch: transfer::text::Columns::new]
4. The block has each key once, starts and ends with its last value, and has GT with two numbers of one byte for each sample.
   AD and PL are integers. Each other field is one integer. [branch: transfer::text::Columns::append]
5. Each allele of a genotype is missing or one of the record, and no allele of the record is a no-call.
   [branch: transfer::text::Columns::append, VCFEncoder::binary_calls]
6. No number is negative, and GQ is at most 99. [branch: transfer::text::Columns::append]
7. The encoder leaves out missing values at the end of a sample. [branch: VCFEncoder::binary_calls]
8. An array ends at its first missing value, and one that starts with it is absent.
   [java: htsjdk/variant/bcf2/BCF2Decoder.java: BCF2Decoder.decodeIntArray:248-279]

**Argument.** By 4 and 5 no decoder of a field fails, and by 2 each value belongs to the sample of its column. The encoder names the
keys that at least one genotype has, GT first and the others in the order of their names. A genotype has a key unless its value
is missing, so the keys left out are those without any value. An allele is printed as its index in the record, which is the
number of the block less one, or as a point. The second number of a pair says whether it is phased. By 6 each integer is printed
as it is: only GQ has a limit, and only negative numbers can mean that a value is missing. The type that the header declares
has no effect on an integer. By 8 a list is printed up to its first missing value.

**Limits.** A block in any other form goes to the decoder, with the errors of the decoder. The encoder remembers 16 headers of
records. Records of further headers are decoded.

**Tests.** `genotype_blocks_are_written_like_decoded_genotypes`

### EQH-VCF-COPY Records that stay text or bytes

**Java.**
- `htsjdk/variant/vcf/AbstractVCFCodec.java`: `AbstractVCFCodec.decodeLine:375-396`
- `htsjdk/variant/vcf/VCFRecordCodec.java`: `VCFRecordCodec.encode:44-46`, `VCFRecordCodec.decode:49-57`
- `htsjdk/variant/vcf/VCFEncoder.java`: `VCFEncoder.write:104-190`
- `htsjdk/variant/variantcontext/writer/VCFWriter.java`: `VCFWriter.add:264-285`
- `htsjdk/variant/variantcontext/writer/BCF2Writer.java`: `BCF2Writer.add:203-220`, `BCF2Writer.canSafelyWriteRawGenotypesBytes:326-335`

**Rust.**
- `src/main/rust/htsjdk/variant/vcf/VCFCodec.rs`: `VCFStreamCodec::block`, `VCFPlainSite`, `VCFSiteInfo::compatible`,
  `VCFProjectedInfo`, `VCFSelectedSamples`, `VCFCallsCodec::calls`, `ScalarInfoPlan`
- `src/main/rust/htsjdk/variant/vcf/VCFRecordCodec.rs`: `VCFRecordCodec::encodeSiteRecord`,
  `VCFRecordCodec::decodeSiteRecord`, `VCFRecordCodec::encodedOnlyPlainSites`
- `src/main/rust/htsjdk/variant/vcf/VCFFileReader.rs`: `BCFCopyReader`
- `src/main/rust/htsjdk/variant/bcf2/BCF2Codec.rs`: `transfer::Plan`
- `src/main/rust/htsjdk/variant/variantcontext/writer/VCFWriter.rs`: `VCFWriter::copyBCF`,
  `VCFWriter::tryWritePlainSite`, `VCFWriter::tryWriteUnfilteredSnp`, `VCFWriter::tryWriteFilteredCalls`,
  `VCFWriter::tryWriteReferenceBlock`, `VCFWriter::tryWriteReferenceBlockWithInfo`, `VCFWriter::tryWriteOrderedRun`
- `src/main/rust/htsjdk/variant/variantcontext/writer/BCF2Writer.rs`: `BCF2Writer::copyBCF`

**Compared with.** `VCFFileReader`, `VCFRecordCodec`, `VCFWriter` and `BCF2Writer` of this library with a
`VariantContext` for each record. Processors: any. Stringency: any.

**Claim.** A reader of compact records gives a record for each record of the ordinary reader, in the same order and with
the same place, and fails at the same record with the same error. `materialize` gives the ordinary record. A method
whose name begins with `tryWrite` and that returns `true` has changed the output, its index and its digest as `add` does for
this record. If it returns `false`, it has changed nothing, and the caller uses `add`. An error is that of `add`. `copyBCF`
does what a loop over the ordinary reader with `add` does. The function given to `afterEach` gets the contig and the start
of each record right after its `add`.

**Premises.**

1. The compact readers use the Tribble readers of the ordinary ones, with one record of look-ahead, and no jobs: their
   codecs do not offer to decode ahead. [code: FeatureCodec::canDecodeAhead]
2. A compact form is made only of a line or frame that the ordinary codec accepts. Otherwise nothing has changed, and the
   ordinary codec gets the line or frame. [branch: VCFStreamCodec::block, VCFPlainSite::checked_locus,
   VCFProjectedInfo, VCFCallsCodec::calls, transfer::Plan::reorder]
3. The samples of the header are sorted, so the ordinary codec defers the genotypes and changes no order.
   [branch: VCFProjectedInfo::new, VCFReferenceBlock::sample_name, VCFCallsCodec::readActualHeader, transfer::Plan::new]
4. The text of a compact form is what `VCFEncoder` writes for the record with the header of the input, and its bytes are
   what the BCF encoder writes. [branch: VCFStreamCodec::block, VCFPlainSite::checked_locus, VCFProjectedInfo,
   VCFCallsCodec::calls, transfer::Plan::reorder]
5. A writer takes the form only if its own header gives the same text or bytes: the samples are the same, and each filter
   and key in the record is declared so that the encoder accepts it and treats a flag alike.
   [branch: VCFSiteInfo::compatible, VCFPlainSite::compatible_samples, VCFCallBlock::matches_header, transfer::Plan::new]
6. A run of `tryWriteOrderedRun` has been written by `VCFRecordCodec` with the header of the writer, from compact forms
   copied verbatim. So its lines are ASCII, and the encoder would write each of them again. The caller has checked
   what the writer would check in addition. [assumed: every caller of `tryWriteOrderedRun` keeps this rule]
7. The record of `tryWriteUnfilteredSnp` is that of a new `VariantContextBuilder` with the given values. The contig is
   printable ASCII, the position is above 0, and the alleles are two different bases of A, C, G and T. The INFO keys
   increase and are not END. Each value is an integer or consists of letters and digits, and the header declares its key as
   one value of this type. [branch: VCFWriter::tryWriteUnfilteredSnp]
8. For a record without genotypes the encoder writes `GT` and `./.` for each sample of the header.
   [java: htsjdk/variant/variantcontext/VariantContext.java: VariantContext.calcVCFGenotypeKeys:274-315]
   [java: htsjdk/variant/vcf/VCFEncoder.java: VCFEncoder.appendGenotypeData:326-406]
9. The value that `tryWriteReferenceBlockWithInfo` adds consists of letters and digits. Its key consists of capital letters,
   comes after END and is declared as one string. [branch: VCFWriter::tryWriteReferenceBlockWithInfo]
10. The names of filters for the genotypes in `tryWriteFilteredCalls` are the text of `getFilters` of these genotypes, or empty
    if they have none. [assumed: every caller of `tryWriteFilteredCalls` keeps this rule]
    `PASS` alone means no filter there, so the method leaves such a call to `add`.
    [java: htsjdk/variant/variantcontext/GenotypeBuilder.java: GenotypeBuilder.filter:404-407]
    [branch: VCFWriter::tryWriteFilteredCalls]
11. The function that the caller gives to `VCFCallsReader::openWithCheckedCalls` returns the FORMAT and sample columns and the
    FILTER column that the encoder would write, or nothing. [assumed: the caller of `openWithCheckedCalls` keeps this rule]
    The writer checks that these filters and FORMAT keys are declared.
    [branch: VCFWriter::tryWriteFilteredCalls, VCFCallBlock::matches_header]

**Argument.** For text, the form of each column has only one spelling. A position has no sign and no leading zero. The
alleles are in upper case and differ. The quality is absent, or formatting its value gives its text again. The filter is
absent, `PASS` or one declared name. Each INFO key occurs once, is declared, and has one printable value without comma,
percent sign and backslash, or no value if it is a flag. So the encoder writes each column as it was, except that it sorts
the INFO keys. The compact form has them in this order too, and keeps the order of the line for `materialize`, because
Java's map shows it for names with the same hash. END changes the end of a record, so a line with it goes to the ordinary
codec, except for a reference block, where END is the only key and gives the end. Genotype columns stay as they are, as
the encoder writes a deferred column unchanged. Calls of the form `0/1` are complete, so filters can be added to them. By 10
each sample then has a filter, and FT is the only key beside GT.

A value that is added by 7 or 9 is printed as it is, and its key stands where the encoder sorts it. By 7 there is no ID, quality
or filter, so these columns are points.

The line number and the last line of the codec change as for an ordinary record, because errors of deferred genotypes
name them. `VCFSelectedSamples` cuts columns of a known width. A sample that is missing gets `./.`, as in the encoder.

For BCF, the plan compares the dictionaries, contigs and samples of both headers once. A frame qualifies if each value has
the type and width that the encoder would choose. The order of the INFO keys is that of Java's map after the record has been
copied, which follows from the hashes as long as no bucket becomes a tree. [model: hash_map]
The genotype block of a record that has not been
decoded is written unchanged by the encoder as well. To write VCF, the plan prints the genotype block as in EQH-BCF-CALLS.

The writers index the place first and write the text then, as `add` does. An error of the index contains the record, so it
is materialized for the message. If a write fails, the first failure of the output counts, as in `add`.

`VCFRecordCodec` copies the text into the sorted runs only if the samples agree and the header declares the keys.
Otherwise it encodes the record, which fails as in Java if missing keys are not allowed. Even a successful encode
can leave lazy genotype columns under a sites-only header. Reading the run then fails, so
`encodedOnlyPlainSites` rules out replay as soon as any site needs the ordinary encoder.

**Limits.** If premise 10 is false, the output differs. In an error of the index, a record of `tryWriteUnfilteredSnp` has no source, as if it came from a new
`VariantContextBuilder`.

`openProjectedSites` leaves the genotypes out of compact records only. Records that the ordinary codec has read
still have them. A projection of `VCFStreamReader::openProjectedVCF` drops INFO fields and FORMAT fields that the caller does not
want from ordinary records, but reports all errors in them. The hash code that Java prints for undecoded BCF genotypes
is different for each object.

**Tests.** `sites_that_stay_text_are_written_like_records`, `reference_blocks_are_written_like_records`,
`a_projection_keeps_the_errors_of_the_ordinary_reader`, `filtered_calls_are_written_like_records`,
`chosen_samples_of_a_line_are_those_of_a_record`, `a_snp_is_written_like_a_record`,
`sorted_sites_are_written_like_sorted_records`, `a_plain_site_with_calls_cannot_be_replayed_under_a_sites_only_header`,
`copied_files_are_those_of_a_loop_over_the_records`,
`records_of_bcf_that_stay_bytes_are_the_records_of_the_file`, `a_copy_that_fails_names_the_same_record`,
`calls_checked_by_the_caller_are_written_like_records`, `passing_genotypes_are_left_to_the_record`, `an_index_gets_the_places_of_records_that_stay_text`

## Reference sequences

### EQH-FASTA-SEQUENTIAL FASTA sequences in one buffer

**Java.**
- `htsjdk/samtools/reference/FastaSequenceFile.java`: `FastaSequenceFile.readSequence:175-210`
- `htsjdk/samtools/util/FastLineReader.java`: `FastLineReader.readToEndOfOutputBufferOrEoln:114-136`

**Rust.**
- `src/main/rust/htsjdk/samtools/reference/FastaSequenceFile.rs`: `FastaSequenceFile::read_bases`
- `src/main/rust/htsjdk/samtools/util/FastLineReader.rs`: `FastLineReader::appendToEoln`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** `read_bases` returns the same bytes or the same error as `readSequence`, and leaves the reader at the same
place.

**Premises.**

1. `limit` is the length of Java's array. With a dictionary that is the length of the sequence stated there, and the
   array never grows, because reading ends when it is full. Without a dictionary it is 131,072 at first and doubles
   when the array is full. [code: FastaSequenceFile::read_bases]
   [java: htsjdk/samtools/reference/FastaSequenceFile.java: FastaSequenceFile.readSequence:175-210]

**Argument.** Java fills its array up to the end of the line or of the array and then removes white space from the end of
what it has. The loop does the same with `limit` in place of the length of the array: `appendToEoln` stops at the
same byte. So white space inside a line is removed at the same places, where the array was full. The buffer
reserves memory for the stated length, which has no effect on the bytes. If that memory is not available, the
buffer grows as needed.

Java also fails for the length of its array alone, and so does this code: with a `NegativeArraySizeException` for a
length below -1 in the dictionary, and without a dictionary at a sequence of 2^30 bases, because the doubled length
does not fit into an int. A length that no Java array can have ends in Java's `OutOfMemoryError`.

**Limits.**

- A length for which the heap of the JVM is too small fails here only if the application has stated this heap.
- Gzip input ends at the first bytes behind a member that are no gzip header. Java is silent there and this code logs a
  warning. What damaged gzip input gives before its error is the subject of EQH-GZIP-PIECES.

**Tests.** `sequences_are_read_like_into_an_array`

**Evidence.** 12,000 commands on random files with long and short lines, white space near the places where an array of
either kind is full, and right, wrong and missing dictionaries, against Java. The limits were run once each.

### EQH-FASTA-INDEXED Windows of an indexed reference

**Java.**
- `htsjdk/samtools/reference/AbstractIndexedFastaSequenceFile.java`: `AbstractIndexedFastaSequenceFile.getSubsequenceAt:199-264`
- `htsjdk/samtools/reference/BlockCompressedIndexedFastaSequenceFile.java`: `BlockCompressedIndexedFastaSequenceFile.readFromPosition:140-153`

**Rust.**
- `src/main/rust/htsjdk/samtools/reference/AbstractIndexedFastaSequenceFile.rs`: `AbstractIndexedFastaSequenceFile::query`,
  `AbstractIndexedFastaSequenceFile::visit_sequence_chunks`
- `src/main/rust/htsjdk/samtools/reference/BlockCompressedIndexedFastaSequenceFile.rs`: `Compressed::read_at`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** For the same files, a window has the same bases as in Java or ends in the same exception, also where Java's
bases are not those of the file. Neither the sequence iterator nor the position of a stream that the caller supplied
changes. `visit_sequence_chunks` passes on the bases of a contig in pieces, which together are those of `getSequence`, or ends
in the same exception. Only if it succeeds are they valid.

**Premises.**

1. A transfer takes its size from the capacity of the buffer, also after a short read. The offset in the file advances
   by the signed count of the read, with Java's correction for a read that starts in a line end.
   [code: AbstractIndexedFastaSequenceFile::query]
   [java: htsjdk/samtools/reference/AbstractIndexedFastaSequenceFile.java: AbstractIndexedFastaSequenceFile.getSubsequenceAt:199-264]
2. Behind a short read, the buffer keeps what it had in the case of a plain file, and has zeros in the case of a
   compressed one. [code: Compressed::read_at]
   [java: htsjdk/samtools/reference/BlockCompressedIndexedFastaSequenceFile.java: BlockCompressedIndexedFastaSequenceFile.readFromPosition:140-153]
3. A compressed file that this reader has opened itself is used by nobody else. The files do not change while they are
   open. [assumed: the caller leaves them alone]
4. An empty block is never reused as the current one. [code: BlockCompressedInputStream::seekAfresh]
5. After a read that fails, and after any block whose data are shorter than its ISIZE, the reader goes back to the
   first block, which it loads again, repeats the read from there, and returns to its old position after this and every
   later read. If the first read is of this kind, the reader returns from the start.
   [code: Compressed::read_at]

**Argument.** By 1 and 2 each transfer copies the bytes that Java copies, including those that are left over from an
earlier read. Java returns to its old position after every read of a compressed file, and this code only after the
first one, which finds damage in the first block. Later the last block stays installed. A seek to another block loads
it as in Java. A seek to the same block finds the bytes that loading it again would give, unless it is empty: Java then
goes on to the next block, and so does this code by 4.

The block that a read finds installed matters in two more cases. A block is decoded into the array of the one before it
if both have the same size. So a block that fails can leave its predecessor damaged, and one with short data ends with
bytes of its predecessor. In Java, the predecessor is the first block or one that the same read loaded. As long as
neither case has occurred, the first block in Java is as it was after the first read. By 5 this code then restores that
state and makes the same calls as Java from there on, so that it also keeps what a failed read did to the first block.

`visit_sequence_chunks` is the same query for the whole contig, with the same reads. It hands over the bases of each read and
then forgets them, where `getSequence` appends them.

If the line width is below the number of bases, the spans overlap, and `overlapping_spans` works out which transfer
fails without reading.

**Limits.**

- Java's correction is right for line ends of one byte. In a file with CR LF it shifts the bases as soon as a read ends
  within a line end, see EQH-FASTA-WARNINGS. This concerns valid files with a right index.
- If premise 3 is false, the result can differ.
- libdeflate can write some bytes behind the last one that it decodes. If the data are short or the block fails, these
  bytes stay in the array, and they depend on the version of libdeflate and on the processor. In 68 windows with other
  bases than in Java, all of these bases were within 45 bytes behind that place.
- A window for which the heap of the JVM is too small fails here only if the application has stated this heap. One that
  no Java array can hold fails as in Java.
- Java computes the column of a base as an int. If a read begins behind base 2^31 of a contig, this int has wrapped
  around, and Java returns wrong bases, among them line feeds. This code returns those of the file. A dictionary cannot
  state such a length, so this concerns only an index without a dictionary.

**Tests.** `nothing_is_reused_after_a_damaged_block`, `windows_are_read_like_into_a_byte_buffer`,
`pieces_of_a_contig_end_in_its_error`, `crlf_split_at_the_read_limit_matches_htsjdk`,
`short_reads_keep_the_unwritten_part_of_this_querys_buffer`

**Evidence.** 124,000 random files, plain and compressed, with right and wrong indexes and dictionaries, against Java. In
100,000 of them only the operations up to the first failure of a reader were compared in full. Then up to 14 windows
with one reader in each of 18,000 compressed files with up to three damaged places, about 40% of the windows behind a
failure: 106 windows had other bases than in Java. The 68 that were examined are those of the third limit.

### EQH-FASTA-WARNINGS Warnings about wrong bases

**Java.** None: HTSJDK returns such bases silently.

**Rust.**
- `src/main/rust/htsjdk/samtools/reference/AbstractFastaSequenceFile.rs`: `AbstractFastaSequenceFile::warn_incomplete`

**Compared with.** The same reader without the checks. Processors: any. Stringency: any.

**Claim.** The checks change only the log. A file gets at most one warning.

**Premises.**

1. The checks look at bytes that have been read or copied and at positions. [code: AbstractIndexedFastaSequenceFile::query]
   [code: FastaSequenceFile::read_bases]
2. A warning is given once for each path. [code: AbstractFastaSequenceFile::warn_incomplete]

**Argument.** By 1 nothing is read, sought or changed for them. A window of an indexed file is reported in three cases. A
base was copied that lies behind the bytes of the read. A read started in a line end of two bytes, where Java's
correction is wrong. Or the bytes that were skipped as a line end are no white space, or a line end or `>` is among the
bases. White space is what the reader without an index removes from the end of a line. samtools counts a blank or a tab
there as part of the line end. None of the three cases occurs with a regular file and its index, except the second with
CR LF. A sequence read without an index is reported if it is shorter than its dictionary states, or has more bases in
the line where the stated length ends.

**Limits.** An index can be wrong and all bases still look like bases: a shifted offset within a line, a stated length
that ends inside the sequence, or a window that touches no line end. These are not noticed.

**Tests.** `white_space_can_end_a_line`

## CRAM

The observations here are the bytes emitted, the decoded records, the order of cursor advances, and errors raised
during normal stream use. The arguments assume enough memory for the block and its models. They exclude resource
exhaustion and the debug formatting of private storage.

### EQH-CRAM-CONTIGS Contigs shared by the sources of a file

**Java.**
- `htsjdk/samtools/cram/ref/ReferenceSource.java`: `ReferenceSource.findInCache:116-123`, `ReferenceSource.addToCache:126-135`,
  `ReferenceSource.findBasesByName:216-238`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/ref/ReferenceSource.rs`: `ReferenceSource::load`, `begins_with`, `Cached`
- `src/main/rust/htsjdk/samtools/cram/ref/SharedContigs.rs`: `Contigs`, `Loaded`, `Kept`, `keep`, `shrink`
- `src/main/rust/htsjdk/samtools/reference/ContigIdentity.rs`: `FileIdentity::new`, `ContigIdentity`

**Compared with.** Java, where each source has weak references to the contigs that it has read itself. Processors: any.
Stringency: any.

**Claim.** A source returns the bases that it would read now, or those that it has read before. A contig that cannot be
read is an error or missing at the same request.

**Premises.**

1. HTSJDK returns the array that it has read before if the garbage collector has not cleared the reference, and reads the
   contig again otherwise. [java: htsjdk/samtools/cram/ref/ReferenceSource.java: ReferenceSource.getReferenceBases:138-181]
2. A source gets the bases of another one only if, at this moment, the system gives the same device, inode, size and times
   of change for the files that both have open, if the index states the same place and line length, and for a compressed
   file the same blocks. [branch: ReferenceSource::load]
3. Bases are shared only if this was so before and after they were read, and if no reader has seen damage by then: a
   short file, line ends among the bases, or a block that depends on the ones before. [branch: ReferenceSource::load]
4. Each source opens its file itself, and reads the start of a contig that it gets from another source. If it cannot, or
   if the bases are others, it reads the complete contig itself. [code: begins_with]
5. Nobody changes bases that others can get, as in premise 2 of EQH-CRAM-REFERENCE.
   [code: ReferenceSource::getSharedReferenceBases]

**Argument.** The bases depend on the bytes of the file, the entry of the index and the places of the blocks. By 2 and 3
these are the same for both sources, so by 5 the second one gets what it would read. By 4 it fails where it would have
failed to open the file or to begin to read. A contig that comes from the own cache is an array that this source had
before, as in 1. It is longer there than a weak reference would hold it, or shorter, and both can happen in HTSJDK too.

**Limits.** If the file is changed without a change of its size and its times, or if only the end of a contig cannot be
read by the second source, it gets the bases of the first one. The warning about a damaged FASTA file comes from each
source that reads it. A contig below 128 KiB is neither shared nor kept, and is read again as if nobody had it. Another
one that was read twice stays in memory. For all sources of the process together, the bound is the size `reuse` that `heap_limit::request` states, or 1 GiB without a
request. The contig that was not used for the longest time goes first, and all go if arrays that a file states need the
room. Before a block of a CRAM slice is decoded, there is room for twice its stated size, because the array grows. While a
source reads a contig, others that want the same one wait for it. No other lock is held then.

**Tests.** `a_shared_contig_is_what_the_source_would_read`, `a_contig_that_comes_back_stays`, `threads_share_contigs`

**Evidence.** 6,000 random rounds, in which several sources read contigs of files that are good, damaged, replaced or
rewritten in between: each result is the one of a source without this cache. 950 small FASTA files, plain and
compressed, most of them with missing, added or changed bytes or with an index that does not fit, each used by seven
Picard commands that write or read CRAM in several orders: files, exit status and messages are those of the state
without sharing in all 6,650 cases.

### EQH-CRAM-PIECES Indexed pieces after eviction

**Java.**
- `htsjdk/samtools/cram/ref/ReferenceSource.java`: `ReferenceSource.getReferenceBases:138-181`,
  `ReferenceSource.getReferenceBasesByRegion:184-206`, `ReferenceSource.getBackingBases:208-214`
- `htsjdk/samtools/cram/build/SliceFactory.java`: `SliceFactory.convertToCRAMRecords:152-173`
- `htsjdk/samtools/reference/AbstractIndexedFastaSequenceFile.java`: `AbstractIndexedFastaSequenceFile.getSubsequenceAt:199-264`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/ref/ReferenceSource.rs`: `ReferenceSource::join_pieces`, `ReferenceSource::pieces`,
  `ReferenceSource::read_piece_range`, `ReferenceSource::recordBases`, `ReferenceSource::regionBases`
- `src/main/rust/htsjdk/samtools/cram/ref/SharedContigs.rs`: `Contigs::scarce`, `Contigs::use_pieces`,
  `Contigs::read_range`
- `src/main/rust/htsjdk/samtools/reference/ContigIdentity.rs`: `ContigIdentity::can_slice`, `ContigIdentity::transfers`
- `src/main/rust/htsjdk/samtools/util/BlockCompressedInputStream.rs`: `BlockCompressedInputStream::file_metadata`
- `src/main/rust/htsjdk/samtools/cram/build/CRAMReferenceRegion.rs`: `CRAMReferenceRegion::record_bases`, `CRAMReferenceRegion::ask`
- `src/main/rust/htsjdk/samtools/cram/build/SliceFactory.rs`: `SliceStaging::add_entry`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::reference_span`
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMCompressionRecord.rs`: `CRAMCompressionRecord::from_window`
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMRecordReadFeatures.rs`: `CRAMRecordReadFeatures::from_window`

**Compared with.** The same requests with a whole contig on every miss. Processors: any. Stringency: any.

**Claim.** For a stable indexed reference the bytes of the requested regions, the read features, the decision to
keep each MD and NM tag, and the slice checksums agree. A piece cannot bypass a failure of the initial whole read.

**Premises.**

1. A successful whole read with the same file, index entry and block index preceded the request. The file has
   shown no damage that would affect an independent read. [branch: Contigs::read_range, ReferenceSource::read_piece_range]
   [entry: EQH-CRAM-CONTIGS]
2. The open file remains readable, its metadata distinguishes changes, and the dictionary uses a consistent name
   for each sequence index. [assumed: stable reference and dictionary during use]
3. The line width is the positive number of bases or one more. The location and the offsets fit in a signed long.
   [branch: ContigIdentity::can_slice] The indexed reader uses the same buffer and line correction as before.
   [entry: EQH-FASTA-INDEXED]
4. The record starts at a positive position and the nonnegative reference-consuming lengths and zero-based end
   fit in a signed integer. Otherwise conversion uses the ordinary lookup.
   [branch: SAMRecord::reference_span, ReferenceSource::read_piece_range]

**Argument.** For B bases and width W, base i is at offset (i / B) W + i % B from the indexed location.
At a transfer boundary the whole read either continues at that offset or has just stopped on the one separator,
which it skips. This argument uses the index even if its description of the actual text is wrong. A short read
that supplied missing bases, misplaced text or order-dependent decompression prevents sharing. In compressed
files an arbitrary intermediate seek could consult a wrong block index entry. Instead each piece starts at the
whole reader's transfer boundary, computed by advancing the uncompressed offset one buffer and skipping a
separator if necessary. Its last base is just before the next boundary or at the contig end. The ordinary query
therefore seeks through the same entry and copies the same prefix. Uppercasing commutes with taking a subrange.

`use_pieces` needs a contig that was evicted, or more bytes of contigs in one file than the budget. Both set `SCARCE`
first. A thread that sees this late reads a whole contig, which gives the same bases.

The writer needs only the interval consumed by the CIGAR. The two comparisons start at one in this window.
Their offsets advance by the same reference-consuming lengths. Clipping at the actual contig end gives the
same missing bases and the same point where MD calculation stops. The record's own coordinates never change.
Where a pool would request an evicted snapshot, it returns the records to the ordinary factory. A window never
becomes a snapshot. A single-reference digest still uses its own alignment span.

Pieces and contigs use the same eviction list and byte counter. Pieces occupy at most a quarter of the budget,
16 MiB and 4096 entries. A slot may take the eviction lock. Eviction neither takes a slot nor waits for space.

**Limits.** The file identity and read-error limits of EQH-CRAM-CONTIGS apply. An in-place edit during a read or
an I/O error outside a requested piece after validation may be seen at a different time. Wider separators, a
missing identity, unsupported name variants and unrepresentable intervals retain whole reads. The memory bound
covers reusable bases. A requested region and live snapshots still belong to their callers.

**Tests.** `pieces_match_the_whole_contig`, `a_shared_contig_is_what_the_source_would_read`, `threads_share_contigs`

### EQH-CRAM-REFERENCE Whole-reference snapshots

**Java.**
- `htsjdk/samtools/cram/build/CRAMReferenceRegion.java`: `CRAMReferenceRegion.fetchReferenceBases:114-132`
- `htsjdk/samtools/cram/ref/ReferenceSource.java`: `ReferenceSource.getReferenceBases:138-181`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/build/CRAMReferenceRegion.rs`: `CRAMReferenceRegion::fetchSequence`
- `src/main/rust/htsjdk/samtools/cram/ref/CRAMReferenceSource.rs`: `CRAMReferenceSource::getReferenceSnapshot`
- `src/main/rust/htsjdk/samtools/cram/ref/ReferenceSource.rs`: `ReferenceSource::getReferenceSnapshot`,
  `ReferenceSource::load_contig`, `ReferenceSource::find`, `ReferenceSource::getSharedReferenceBases`

**Compared with.** A fresh copy of the sequence for each fetch. Processors: any. Stringency: any.

**Claim.** A region sees the same bases as a fresh whole-sequence copy.

**Premises.**

1. The source looks up the sequence on every fetch, including name variants and digest aliases, and the region gets the
   allocation that the lookup returns. A lookup that fails with an error leaves the one of the last fetch as it was. Only
   a `SAMException` of the file means that it does not have the sequence, as in `findBasesByName`. `regionError` gives any
   other failure back with its class. [branch: ReferenceSource::load_contig]
2. Nobody can change the bytes of an allocation that a region can get. If a caller asks for a handle that can change
   them, the source makes an array of its own for the handle, which takes the place of the allocation in the cache. As
   long as this array lives, each fetch copies it. [code: ReferenceSource::getSharedReferenceBases]
3. A change of the bases of a region first detaches them from the allocation.
   [code: CRAMReferenceRegion::getCurrentReferenceBasesMut]

**Argument.** By 1 the region has the bases that the lookup returns now, and by 2 and 3 nobody changes them while it has
them. Switching to a fragment or an embedded reference replaces the region as before. Whether the lookup reads the
contig again is the matter of EQH-CRAM-CONTIGS.

If the source fails with an error, both forms keep what HTSJDK keeps: the region has the number of the new contig, and
the place and the bases of the old one. The next request for this contig with the same start and length is then
answered with the old bases. A slice of one contig fails at its MD5 then, if the bases are others. In a slice of
several contigs nothing is checked, and its records get wrong bases, in HTSJDK as here.

**Limits.** The source holds the contig of the last fetch, so it stays while the region holds a fragment and while the
next contig is loaded, where the region alone would have freed it. The default trait method obtains an owned result from
the existing lookup, so custom sources need no caching assumption, but copy the contig for each slice. The sources
that only wrap another one (`PluginReferenceSource`, `SharedReference`, `SharedSource`) pass the call on.

**Tests.** `a_region_sees_the_bases_of_a_fresh_copy`, `the_container_after_a_failed_one_has_the_bases_of_java`,
`a_damaged_sequence_is_not_a_missing_one`

**Evidence.** 360 random sequences of about 600 operations on a region and its source, which switched between sequences,
whole references and fragments and changed region and shared bytes. Conversions with external, embedded and missing
references. 400 small files were read to the end with a source that fails once, in 124 cases during a container: the same
errors, records and bases as with HTSJDK, also where a later container shows bases of the region before the failure.

### EQH-CRAM-VIEW Regions without a copy

**Java.**
- `htsjdk/samtools/cram/ref/ReferenceSource.java`: `ReferenceSource.getReferenceBasesByRegion:184-206`,
  `ReferenceSource.getBackingBases:208-214`
- `htsjdk/samtools/cram/build/CRAMReferenceRegion.java`: `CRAMReferenceRegion.fetchReferenceBasesByRegion:149-183`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/ref/ReferenceBases.rs`: `ReferenceBases`
- `src/main/rust/htsjdk/samtools/cram/ref/CRAMReferenceSource.rs`: `CRAMReferenceSource::regionBases`
- `src/main/rust/htsjdk/samtools/cram/ref/ReferenceSource.rs`: `ReferenceSource::regionBases`
- `src/main/rust/htsjdk/samtools/cram/build/CRAMReferenceRegion.rs`: `CRAMReferenceRegion::tell_ahead`
- `src/main/rust/htsjdk/samtools/CRAMAhead.rs`: `Ahead::region_has`, `Ahead::replace_fragment`

**Compared with.** A copy of the bases for each request, as in Java. Processors: any. Stringency: any.

**Claim.** A region has the bases, or gets the error or the warning, that it would get with a copy, at the same request.
Nobody sees a change of these bases by somebody else.

**Premises.**

1. The array of a contig is complete and in upper case before anybody gets a part of it. All checks of a request and the
   end of the contig are the same with and without a copy. [code: ReferenceSource::regionBases]
2. An `Arc` that others can have gives no access for a change, and `ReferenceBases` gives none but `to_mut`, which
   first makes an array of its own. [type: ReferenceBases]
3. The array that a caller of `getSharedReferenceBases` can change is another one, and its regions are copied. So are
   pieces, and the answers of a source that has only `getReferenceBasesByRegion`.
   [code: ReferenceSource::getSharedReferenceBases] [entry: EQH-CRAM-REFERENCE, EQH-CRAM-PIECES]

**Argument.** By 1 the part has the bytes that a copy would have at the time of the request, and by 2 and 3 it keeps them.
The checks of the region use the length of the part, which is that of the copy.

**Limits.** A region keeps the whole contig, as it does after `fetchSequence`, and not only a part. In general the source
keeps the same array. If the source goes on to another contig, the region and the digests ahead still have the old one until
the request returns. Then `tell_ahead` ends each digest that uses it without a charge, and it goes at the latest when the
job is at the end of its piece of 1 MiB. If the request fails, the region keeps the old contig until the next request that
does not fail, or until its end. Several regions that take turns with one source can have one contig each.
A contig that is still in memory is not read again, see the limits of EQH-CRAM-CONTIGS.

**Tests.** `a_region_is_lent_unless_somebody_can_change_it`, `bases_of_a_region_never_change_for_others`,
`a_region_sees_the_bases_of_a_fresh_copy`, `pieces_match_the_whole_contig`,
`digests_ahead_change_no_result_and_no_request`.

### EQH-CRAM-POOL Containers from the pool

**Java.**
- `htsjdk/samtools/CRAMContainerStreamWriter.java`: `CRAMContainerStreamWriter.writeAlignment:100-105`,
  `CRAMContainerStreamWriter.finish:130-147`
- `htsjdk/samtools/cram/build/ContainerFactory.java`: `ContainerFactory.getNextContainer:103-132`,
  `ContainerFactory.getFinalContainer:140-153`, `ContainerFactory.makeContainer:199-215`
- `htsjdk/samtools/cram/build/SliceFactory.java`: `SliceFactory.createSlices:131-148`,
  `SliceFactory.convertToCRAMRecords:152-173`
- `htsjdk/samtools/cram/build/CRAMReferenceRegion.java`: `CRAMReferenceRegion.fetchReferenceBases:114-132`,
  `CRAMReferenceRegion.fetchReferenceBasesByRegion:149-183`
- `htsjdk/samtools/cram/build/CompressionHeaderFactory.java`: `CompressionHeaderFactory.createCompressionHeader:91-106`
- `htsjdk/samtools/cram/compression/TrialCompressor.java`: `TrialCompressor.compress:86-149`

**Rust.**
- `src/main/rust/htsjdk/samtools/CRAMContainerStreamWriter.rs`: `CRAMContainerStreamWriter::write_record`,
  `CRAMContainerStreamWriter::write_finished`, `CRAMContainerStreamWriter::drop`
- `src/main/rust/htsjdk/samtools/cram/build/ContainerPool.rs`: `Pending::fill`, `Fields::extent`, `plain_tags`,
  `ContainerPool::add`, `ContainerPool::close_slice`, `ContainerPool::submit`, `ContainerPool::take`,
  `ContainerPool::print_messages`
- `src/main/rust/htsjdk/samtools/cram/build/ContainerJob.rs`: `ContainerJob`
- `src/main/rust/htsjdk/samtools/cram/build/SliceFactory.rs`: `SliceStaging::begin_requests`, `SliceStaging::repeat`
- `src/main/rust/htsjdk/samtools/cram/build/CRAMReferenceRegion.rs`: `CRAMReferenceRegion::ask`,
  `CRAMReferenceRegion::ask_piece`, `CRAMReferenceRegion::repeat`, `CRAMReferenceRegion::repeat_piece`
- `src/main/rust/htsjdk/samtools/cram/build/ContainerFactory.rs`: `ContainerFactory::assemble`
- `src/main/rust/htsjdk/samtools/cram/build/CompressionHeaderFactory.rs`: `CompressionHeaderFactory::plans`,
  `CompressionHeaderFactory::adopt`
- `src/main/rust/htsjdk/samtools/cram/compression/ExternalCompressor.rs`: `ExternalCompressor::plan`,
  `ExternalCompressor::settle`
- `src/main/rust/htsjdk/samtools/cram/compression/BZIP2ExternalCompressor.rs`: `BZIP2ExternalCompressor::inherit`
- `src/main/rust/htsjdk/samtools/cram/structure/CompressionHeaderEncodingMap.rs`:
  `CompressionHeaderEncodingMap::plans`, `CompressionHeaderEncodingMap::settle`
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMCompressionRecord.rs`: `CRAMCompressionRecord::encodable`
- `src/main/rust/htsjdk/samtools/cram/structure/ReadTag.rs`: `ReadTag::encodable`

**Compared with.** The same writer without a pool: its factory collects the records and makes each container on the
calling thread. Processors: any. Stringency: any.

**Claim.** For every sequence of calls and every number of threads, the file and its index receive the same bytes. A
record that a step of the writer refuses is refused in the same call with the same error, and the same containers are
written before. After a failure of the output that lasts, or if the caller drops the writer then, the file holds the
same bytes, and the same error is reported. The source of the reference gets the same requests in the same order. Each
answer, also a failure, is used where the factory would use it. The messages of the source are the same.

**Premises.**

1. Results come in the order of the jobs. [entry: EQH-POOL]
2. A codec makes the same bytes from the same data, arguments and context. A compressor whose result depends on more
   has no plan, and then the writer has no pool. With the feature `scoped-cram-bzip2`, a thread can have an encoder of
   its own for BZIP2 blocks: a job uses that of the thread that submits it. [branch: ContainerPool::new,
   BZIP2ExternalCompressor::inherit]
3. A `TrialCompressor` uses up at most one block of its span for each slice. [code: TrialCompressor::next]
4. A slice goes to a job only if no step refuses any of its records. A record that is refused keeps the errors that it
   reports only once, and the messages that LENIENT prints in their place.
   [branch: Pending::fill, SAMRecord::hasPendingError]
5. What `SliceFactory.rs` converts a record to depends on the record, its sequence, the read groups of the header, two
   settings, and its index in the slice. [code: convert]
6. Before the program reports an error of its own about a record, it calls `settle`, and it closes or drops the
   writer. [assumed: as for EQH-BGZF-POOL]

**Argument.** `ContainerPool::add` calls the same functions as the factory, with the same arguments, to decide whether a
slice or a container is complete. So the slices have the same records and the same contexts. The records of a
slice are kept in packed form, which gives them back as they were (EQH-PACKED-RECORDS).

A container depends on those before it in three ways only: its offset, the counter of records, and the state of the
compressors. All of that is applied on the calling thread, in the order of the containers: `assemble` gets the offset
from the writer, and `settle` changes the state of a compressor as `compress` does. By 3, a trial that has a winner
for more blocks than are ahead will still have it when the block arrives, and then its result is enough. Otherwise the
job makes the results of all candidates. The descriptors of the tags, the dictionary and the matrix are computed from
the records of the container, in the job by the same functions.

The factory asks the source for sequences when a slice is complete, in the order of its records, and for the part that
each slice covers when the container is complete. The pool asks at the same moments, with the same region
(`CRAMReferenceRegion`), which decides whether a request is necessary. Before that it has checked all records of the
slice, so no step that comes before a request in the factory can fail any more. The answers need not agree with each
other: a run of records gets the sequence of its own request, and the MD5 of a slice comes from the answer for its part.
If the part that the job computes is another one, the job returns the records. The pool keeps all answers of a
container. If the factory has to make it, the region goes back to its state before the first of these requests. The
factory then comes to the same requests and gets the kept answers, and after the last of them it asks the source.

What the source prints for a container waits until those before it have been written. If one of them fails, it is
never printed.

If a record does not pass the checks of 4, the pool first writes the containers in flight. Then the factory gets the
records of the unfinished container, and all others until it has made this container. So it finds the error itself, with
the state that it would have without a pool. That includes the errors that only the first getter reports: tags that
cannot be decoded, a long CIGAR that is not in its tag, and a CIGAR that STRICT refuses. Later getters give no tags, or
the CIGAR. So the checks ask for these errors before they call any getter that could report one. The question leaves
them where they are. The other errors, of the name, the bases and the qualities, come with each call. If the source has given pieces for its records, the factory makes the next
container, too. The checks may refuse a valid record. If they accept one that a job
cannot handle, the job returns its records, and the factory makes this container when its turn has come. The bytes
and the error are the same then, only the call can be a later one.

Only the calling thread writes. After a failure of the output the pool is given up, and the factory has the record
behind the failed container, as without a pool. `settle`, `finish` and the destructor write all complete containers.

**Limits.**

- A failed write is noticed up to two containers per thread later than without a pool. The program can
  have passed more records until then, and printed its own lines about progress. The records are lost, as the failed
  container is. The source has been asked for the containers behind the failed one. That costs time and changes the
  state of the source, but there is no message.
- A program that writes several files goes on with the others until it notices the failure. These can get more
  complete containers than without a pool, and their number depends on the speed of the threads.
- If the output works again after a failure and the caller goes on or closes the writer, the file can be another one.
  Without a pool the failure comes from a record, and `finish` writes the rest. With a pool it can come from `finish`.
- A shared record is read when its slice is complete, with and without a pool. After a failure of the output the
  factory has a copy of the record behind the container and does not see later changes of it.
- There are at most two containers in flight for each thread. They keep the sequences of their records
  and the parts for the MD5. If these need more than 256 MiB besides those of the newest container, the writer waits.
  In name order a slice needs nearly all sequences of a genome. The factory makes a container if the sequences of one
  of its slices are larger than the limit for contigs that stay in memory (EQH-CRAM-CONTIGS), or if the source has
  given different copies of the same sequences for it that need more than 64 MiB.
- The limits hold for each writer. A finished container stays in memory until its writer gets the next record or is
  closed, so a program with many open files keeps up to two containers for each thread in each of them.
  Records that `PackedRecords` refuses stay there too, since the thread that made them is faster at freeing them.
- Warnings about records can come in another order than those of the reference source.
- A map of encodings from the caller has no pool, since its compressors can have any state.

**Tests.** `the_pool_does_not_change_a_cram_file`, `a_trial_with_a_plan_chooses_the_same_block`,
`a_change_of_the_settings_ends_the_pool`, `a_damaged_record_fails_in_the_pool_as_without_it`,
`a_question_for_errors_takes_none_away`, `an_encoder_of_the_calling_thread_reaches_its_containers` (with the feature)

**Evidence.** 4,500 random lists of records with unusual fields, shared records and BAI or CRAI indexes, and as many
outputs that fail at a chosen byte, with 1, 2, 3 and 8 CPUs. The source lacks a contig, fails at a chosen request, gives
other bases each time, or gives pieces. The test compares the bytes, the errors, the requests with their answers and the
messages of the source. It takes the containers as early as possible, as late as possible and as the clock decides.
6,800 conversions of 800 random BAM files with random settings, with 2, 3 and 8 threads. 3,864 runs of Picard commands
with CRAM output and damaged input, full devices and size limits, with no limit and with 1, 2, 4, 8 and 16 threads:
same files and exit status as before the pool. The messages are the same but for the numbers in the lines of
MarkDuplicates about free memory and data points, which also differ between two runs without a pool, and for a line
about progress in 2 runs with a full device. In 218 runs that fail because of their input, Picard leaves files with the
same containers and the same records, also without an end marker. A program with 25 open CRAM files and one with 30,
each with 8 threads, wrote the same bytes as before the pool, with less memory and at most 1 % more CPU time.
1,170 lists with up to three damaged records of a BAM file: nine kinds of damage and none, 13 things that a program does
with a record before it writes it, three stringencies, three places. Each comes with and without shared records.

### EQH-CRAM-AHEAD Packed CRAM slices and speculative block decoding

**Java.**
- `htsjdk/samtools/cram/structure/Slice.java`: `Slice.validateReferenceBases:773-784`, `Slice.referenceMD5IsValid:786-794`
- `htsjdk/samtools/cram/structure/CRAMRecordReadFeatures.java`: `CRAMRecordReadFeatures.restoreBasesAndTags:535-872`
- `htsjdk/samtools/CRAMFileReader.java`: `CRAMFileReader.getIterator:320-335`
- `htsjdk/samtools/CRAMIterator.java`: `CRAMIterator.nextContainer:92-124`
- `htsjdk/samtools/cram/structure/Container.java`: `Container.getSAMRecords:305-324`
- `htsjdk/samtools/cram/structure/Slice.java`: `Slice.deserializeCRAMRecords:501-518`
- `htsjdk/samtools/cram/structure/SliceBlocksReadStreams.java`: `SliceBlocksReadStreams.SliceBlocksReadStreams:32-49`
- `htsjdk/samtools/cram/encoding/reader/CramRecordReader.java`: `CramRecordReader.readCRAMRecord:156-344`
- `htsjdk/samtools/cram/structure/Slice.java`: `Slice.normalizeCRAMRecords:533-610`
- `htsjdk/samtools/cram/structure/CRAMCompressionRecord.java`: `CRAMCompressionRecord.toSAMRecord:330-381`, `CRAMCompressionRecord.resolveQualityScores:434-476`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/build/CRAMReferenceRegion.rs`: `CRAMReferenceRegion::snapshot`
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMRecordReadFeatures.rs`: `CRAMRecordReadFeatures::restoreBasesAndTags`
- `src/main/rust/htsjdk/samtools/cram/io/DefaultBitInputStream.rs`: `DefaultBitInputStream::rewind`
- `src/main/rust/htsjdk/samtools/CRAMFileReader.rs`: `CRAMFileReader::getIterator`
- `src/main/rust/htsjdk/samtools/CRAMIterator.rs`: `CRAMIterator::read_ahead`, `CRAMIterator::fill`, `CRAMIterator::decode`, `CRAMIterator::restore`
- `src/main/rust/htsjdk/samtools/CRAMAhead.rs`: `Ahead`, `Ahead::fill`, `Ahead::look`, `Ahead::take`, `Ahead::predict_digests`, `Ahead::bases_for`, `Ahead::take_digest`, `Ahead::replace_fragment`, `Decoders::take`, `SliceDigest`, `SliceDigest::finish`, `decode`, `Decoded::accept`
- `src/main/rust/htsjdk/samtools/cram/structure/Container.rs`: `Container::records`, `Container::append_records`
- `src/main/rust/htsjdk/samtools/cram/structure/Slice.rs`: `Slice::read_records`, `Slice::read_payload`, `Slice::prepare_reference`, `Slice::fetch_record`, `Slice::fetch_single`, `Slice::validate_digest`, `Slice::reference_digest`, `Slice::restore_mates`
- `src/main/rust/htsjdk/samtools/CRAMPackedSlice.rs`: `Plan::read`, `Plan::new`, `PackedSlice::finish`, `Ready::next`, `Fixed::convert`, `PackedSlice::unpack`
- `src/main/rust/htsjdk/samtools/cram/encoding/reader/CramRecordReader.rs`: `BoundTag`, `CramRecordReader::read_record`, `pack_tag`
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMCompressionRecord.rs`: `CRAMCompressionRecord::sam_flags`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::set_cram_tags`, `SAMRecord::from_indices`
- `src/main/rust/htsjdk/samtools/PackedRecords.rs`: `PackedRecords::append_plain`
- `src/main/rust/htsjdk/samtools/cram/structure/SliceBlocksReadStreams.rs`: `SliceBlocksReadStreams::from_blocks`, `SliceBlocksReadStreams::rewind`
- `src/main/rust/htsjdk/samtools/cram/structure/CompressorCache.rs`: `CompressorCache::apply_lookup`, `CompressorCache::embedded`
- `src/main/rust/htsjdk/samtools/cram/compression/fqzcomp/FQZCompDecode.rs`: `FQZCompDecode::predict`
- `src/main/rust/htsjdk/samtools/cram/compression/range/RangeDecode.rs`: `RangeDecode::predict`
- `src/main/rust/htsjdk/samtools/cram/compression/BZIP2ExternalCompressor.rs`: `BZIP2ExternalCompressor::predict`
- `src/main/rust/htsjdk/samtools/cram/compression/LZMAExternalCompressor.rs`: `LZMAExternalCompressor::predict`
- `src/main/rust/htsjdk/samtools/cram/compression/rans/RANSDecode.rs`: `DecodingTables`, `DecodingTables::start_slice`
- `src/main/rust/htsjdk/samtools/cram/compression/rans/RANS4x8Decode.rs`: `RANS4x8Decode::uncompress`
- `src/main/rust/htsjdk/samtools/cram/compression/rans/RANSNx16Decode.rs`: `RANSNx16Decode::uncompress`, `RANSNx16Decode::advance`
- `src/main/rust/htsjdk/samtools/cram/compression/nametokenisation/NameTokenisationDecode.rs`: `decode`
- `src/main/rust/htsjdk/samtools/cram/compression/nametokenisation/TokenStreams.rs`: `TokenStreams::withSharedRansDecoder`
- `src/main/rust/htsjdk/samtools/util/GzipCodec.rs`: `GzipCodec::complete_member`
- `src/main/rust/htsjdk/samtools/util/Parallelism.rs`: `in_job`

**Compared with.** The ordinary sequential file iterator. Processors: any. Stringency: any.

**Claim.** Each call observes the same records, reference requests and answers, warnings, and errors in the same
order. Closing the iterator discards any unused predictions without consulting the reference.

**Premises.**

1. Positional reads on a regular file do not change the data, file position or success of subsequent reads.
   [assumed: ordinary file semantics and sufficient resources]
2. Only a sequential scan can predict. A nested pool job cannot start a prediction or take a result.
   [branch: CRAMFileReader::getIterator, Ahead::fill, Ahead::take]
3. The buffered reader supplies the entire predicted frame, byte for byte. Jobs return in submission order.
   [branch: Ahead::take] [entry: EQH-POOL]
4. A successful prediction used the same block order, data and output sizes. No job looks up bases,
   prints diagnostics or accepts a short gzip member.
   [code: SliceBlocksReadStreams::from_blocks, GzipCodec::complete_member] [type: Decoded]
5. Each rANS lookup used by a job was written in that job. A table reset clears frequencies and symbols
   but leaves the lookup bytes intact. [code: DecodingTables::start_slice, DecodingTables::resetDecoderState]
   [branch: RANS4x8Decode::uncompress, RANSNx16Decode::advance]
6. All packed reads have preserved names. A placement is either positive with a reference or
   unmapped at zero. Neither can warn. The ordinary header parser still emits its own warnings.
   Experimental encodings are excluded. [branch: Plan::new, CramRecordReader::read_record]
7. Each dictionary row has distinct ASCII keys, with no CG, cF or RG. Each of its payloads
   is a complete typed field representable in BAM. [branch: Plan::new, pack_tag] [entry: EQH-PACKED-TAGS]
8. Packing on the iterator starts with fresh byte readers and a fresh bit buffer. No admitted
   series marks its input. [code: SliceBlocksReadStreams::from_blocks, Slice::read_payload]
9. The SAM header used to check indices remains immutable. The slice keeps the stringency at
   decode time even if the caller changes the policy for validation. [type: CRAMIterator, Ready]
10. A predicted digest covers exactly the bytes that it names. The reader compares all of them with the
    start of the requested digest input, unless both are the same place in memory, which nobody can
    change. [code: Ahead::bases_for, SliceDigest::finish] [entry: EQH-CRAM-VIEW]
    [branch: Slice::reference_digest]

**Argument.** The iterator still reads and checks the container before using the result. It handles all compression header
diagnostics and is the only interpreter of slice tags and reference requests. A single landmark selects one slice. The job reads
its block count from the same position in the raw slice header and requires exact exhaustion of the frame.
A failed prediction supplies nothing, so the ordinary decoder reports any failure at its original position.
A missing charge or unsuitable container leaves a gap in the queue. The checked header length
predicts where to look for the next frame. Premise 3 applies independently to that frame, even
if the length in the preceding header was wrong. The queue takes no job for a gap.

The arithmetic and FQZComp decoders have no state between calls. They run the same loops
with additional size checks in predictions. This includes arithmetic token streams and the
arithmetic external compression mode. The bzip2 and XZ readers must reach the end of the first
member with exactly the expected output length. A bounded read allows one more byte, so a
trailing check failure cannot be hidden by filling the output. The XZ filter and chunk scan
only rules out predictions. The ordinary XZ reader still verifies the member.

For large overlapping single-reference intervals the pool can compute the digests of the next
slices while the iterator restores and delivers records, each digest completely and in a job of
its own. This is long work ahead in the sense of EQH-POOL, so no decoding waits behind it. The headers of the next containers name the spans. The jobs use only arrays that this
iterator already has: one fragment, which is a whole contig if the source has lent it, and otherwise
a small saved lead before it for a span that begins earlier. A digest belongs to one container and goes with it, whether the iterator asks for it or not.
The next request and span warning still occur on the iterator. By premise 10 the digest state can replace
processing the same prefix of the actual input. The iterator adds the remaining bytes and
compares with the slice header at the original point. A shorter or different prefix, a bad
span or no prediction uses the ordinary calculation. Neither matching coordinates nor the
header M5 can authorize reuse. Only the original region holds a reference to the source.

Embedded reference decoding at the original normalization point uses a separate cache
on the calling thread. Each embedded rANS, Nx16 or name decoder starts with all lookup
bytes zero, including after errors. This preserves the fresh lookup state even for incomplete
frequency ranges. It neither reads nor writes the data-series decoder's lookup table.
The other methods have independent block state. A job can reuse a set of decoders after
copying out its changes. Each use starts with every written prefix length reset to zero.
By premise 5 the job cannot depend on a previous use, even across readers.

For each rANS row the union of writes is a prefix, since each table starts at zero and fills contiguous ranges.
By premise 5 a successful job cannot have depended on the previous contents. Applying the final prefixes to
the reader's caches preserves even the untouched tails that a later malformed block might consult. The reader
charges decoded arrays in block order. If a reservation fails it rebuilds the affected cache through that
block. The reader releases the reservation before the reference request as it does after deserialization.

The dictionary now stores the slot of each tag codec in the sorted map iteration order. Binary search
uses the same key as the old per-record lookup. Repeated keys still advance the same reader and an
absent codec is still reported only on use. Both paths read the same series in the same order.
A worker reads the compression header with a private warning callback. The slice header gives
the same reference, start, count and counter. On the iterator the original header and ordinary
decompressed blocks suffice, regardless of compression method. If packing fails there, resetting
the core byte cursor, buffered bits and every external cursor and constructing fresh series readers
gives the original deserialization by premise 8. This repeats no block decompression, cache
change, warning or reference request. A worker that abandons packing also rewinds the
streams and returns them together with the original cache changes.

On success, qualities depend only on the input scores, features and flags. Mate restoration uses the
original starts and precomputed alignment ends, never the discarded feature buffers. Names already
exist. Thus these successful steps commute with fetching the region. The iterator prepares the slice
reference (including an embedded block) as before. For several references it asks for each mapped
record with known bases in order, immediately before restoring it. An error stops that loop. An
unmapped record keeps the bases from its series and the absent CIGAR. For a featureless full match
at a nonnegative offset within an int-sized reference, the available length proves the source range
is in bounds. Appending it to a reserved vector writes exactly the bytes the array copy would write.
The same normalization and MD comparisons follow. Short and invalid ranges retain the checked copy.

All restorations precede checks of reference, mate and group indices in conversion order. In a
single slice, the iterator can then postpone the owned record until the caller reaches it. By premise
9 those checks still hold. Initializing both names directly skips only the placeholder fields that
the setters would replace. The restored vector moves into the record. Validation still runs on
delivery. Advancing within the container first materializes the untouched tail, preserving borrowed
edits. Returned records still cause the original second decode. Several slices are materialized
one at a time, so a conversion failure precedes the next slice's requests.

For each admitted field the tag name, type and bytes have the same interpretation in ReadTag and
BinaryTagCodec, including unsigned four-byte integers, floats, hexadecimal strings and arrays.
For arrays and hexadecimal strings the ordinary ReadTag decoder must consume the entire value.
If an index cannot represent this record, the list decoder supplies its values to the ordinary
setters. As in CRAM conversion these receive the array values without BAM unsigned-array flags.
The index or list detects stored MD and NM independently.
Each suppresses just its own addition. As in the ordinary path the decoder computes neither if
both are present or reference bases are absent. A successful scalar index therefore represents the same sorted list as the setters.
Non-ASCII or oversized generated text can still use the ordinary setters. The bytes count as read,
with no CG callback. Writers and further packed batches restore key order and integer widths by
the same scalar rewrite as a packed BAM edit. Induction over the calls gives the claim, including
the case where a reference request fails only once.

**Limits.** Predictions require a regular Unix file, multiple threads and CRAM 3.x. The global admission
budget is 128 MiB in charges of 32 MiB for frame, streams and scratch. A frame is at most 2 MiB, with
1 to 10,000 records and 2 to 256 data blocks. Decoded data is at most 4 MiB per slice and 2 MiB per block.
All nine compression methods can run in a job. FQZComp permits 10,000 reads and 6 MiB
of quality model payloads including a per-allocation allowance. XZ permits one block with
one LZMA2 filter, an 8 MiB dictionary or smaller and one index entry. The arithmetic decoder
charges stripe parents and children against 4 MiB and allows four levels of child decoding.
Extra limits on stripe nesting, sizes, token columns and token lengths, or a full budget,
only cause sequential decoding of the affected container. Prediction stops on an incomplete
64-byte preview, a bad header CRC, EOF or a frame mismatch.
A worker packs only with a compression header of at most 4096
bytes. The iterator also packs after the ordinary decompressor, including on one thread, on
queries and for blocks outside the worker limits. Neither path packs experimental or recursive descriptors.
Each read has at most 1 MiB of bases, 4096 name bytes, 64 tags and 256 features.
After codec scratch is released, a batch holds at most 4 MiB of variable data, 1 MiB of edits
and 10,000 fixed entries. The same variable data bound applies to names, scores and unplaced
bases retained in temporary records between iterations. The sum of read lengths is at most
4 MiB. Larger slices use ordinary records. One spare batch (under 6 MiB) can be reused.
A reader can keep one such batch with its restored records in the ordinary container cache.
A fragment has at most 31 MiB of capacity and takes one of the same charges, with which it goes.
All digests that use it share it. A lent contig of any size needs no charge as long as the region
has it. There are no digests for a slice behind one on another contig then, unless the contig is
small enough for a charge. There are digests for at most `2 * threads() - 1` slices behind the
present one, which are 15 for the 8 threads that are used at most by default. So many are needed because the
reader submits nothing while it computes a digest itself. It does that while it waits: the digest that it needs, if
nobody has begun it, or else another one. In this time each other thread ends the digest that it has begun and
needs one more. Each has a digest state of about 100 bytes
and a lead of at most 64 KiB, which can be shared too: together less than 1 MiB for 15 slices. Their number adds no bases. They use the
contig that the region has anyway, or a fragment with a charge, of which the whole process has four at most.
If the source gives pieces, or an array that can change, every fragment needs a charge. Then the budget
decides which slices get a digest, not this number.
Without a free charge there is no new fragment, so slices of several large sequences in turn get
fewer digests ahead. After an error, or when the iterator is closed or dropped, no digest is kept. Those that nobody
has begun never start (EQH-POOL). Each running one ends after at most 1 MiB more, and nobody waits for it.
An error or the end can be late by one digest, if the iterator has begun it while it waited for another. The admission limit applies to jobs and their results,
excluding the ordinary reader, allocator overhead and worker stacks. Two idle sets of up
to three rANS decoders each add about 13.5 MiB of tables across all workers. The ordinary
reader can also retain a separate embedded-reference cache per calling thread, allocated
only for the methods encountered. Extra file reads, elapsed time,
process memory and resource exhaustion are outside the claim.

**Tests.** `the_pool_decodes_without_looking_up_reference_bases`, `speculative_bytes_are_bounded`,
`packed_and_restarted_series_make_the_same_reference_requests`,
`advancing_materializes_the_tail_and_keeps_borrowed_edits`,
`a_rare_tag_does_not_restart_its_slice`, `prediction_checks_sizes_and_finishes_compressed_members`,
`the_prediction_goes_on_behind_a_container_without_a_job`,
`a_job_leaves_the_tables_of_its_slice_to_the_reader`,
`small_embedded_slices_reuse_an_independent_decoder`,
`digests_ahead_change_no_result_and_no_request`, `a_changed_base_in_the_lead_is_found`,
`a_digest_that_nobody_needs_ends_soon`.

**Evidence.** Compared requests and delivered record counts with a changing source, including
absent data, failures and changes inside the prefix, overlap and suffix. Changing the header M5
alone does not replace slice validation. Mutants skipping either byte comparison failed.

### EQH-CRAM-SERIES Shared data-series streams

**Java.**
- `htsjdk/samtools/cram/encoding/CRAMEncoding.java`: `CRAMEncoding.buildReadCodec:81-83`, `CRAMEncoding.buildWriteCodec:91-93`
- `htsjdk/samtools/cram/encoding/ByteArrayLenCodec.java`: `ByteArrayLenCodec.read:27-30`
- `htsjdk/samtools/cram/encoding/external/ByteArrayStopCodec.java`: `ByteArrayStopCodec.read:28-45`
- `htsjdk/samtools/cram/encoding/external/ExternalByteArrayCodec.java`: `ExternalByteArrayCodec.read:16-19`
- `htsjdk/samtools/cram/io/CRAMByteReader.java`: `CRAMByteReader.readFully:60-69`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/encoding/EncodingFactory.rs`: `FactoryEncoding::shared_leaf`, `SharedExternal`,
  `SharedHuffman`, `FactoryCodec::read_reusing`
- `src/main/rust/htsjdk/samtools/cram/encoding/CRAMCodec.rs`: `CRAMCodec::readReusing`
- `src/main/rust/htsjdk/samtools/cram/encoding/ByteArrayLenCodec.rs`: `ByteArrayLenCodec::readReusing`
- `src/main/rust/htsjdk/samtools/cram/encoding/external/ByteArrayStopCodec.rs`: `ByteArrayStopCodec::readReusing`
- `src/main/rust/htsjdk/samtools/cram/encoding/external/ExternalByteArrayCodec.rs`: `ExternalByteArrayCodec::readReusing`
- `src/main/rust/htsjdk/samtools/cram/encoding/reader/DataSeriesReader.rs`: `DataSeriesReader::readDataReusing`
- `src/main/rust/htsjdk/samtools/cram/io/CRAMByteReader.rs`: `CRAMByteReader::readFullyReusing`

**Compared with.** Java, whose codecs are bound to their streams once. Processors: any. Stringency: any.

**Claim.** Codecs that share the streams of a slice give the same interleaved reads and writes as HTSJDK's codecs,
including shared length and data streams.

**Premises.**

1. An external codec keeps its position in the selected reader or writer and has no other state. Its constructor
   only stores its arguments: it cannot fail and prints nothing. [code: FactoryEncoding::leaf]
2. A canonical Huffman table depends only on its descriptor. It is built and checked once for each bound series.
   [code: FactoryEncoding::shared_leaf]
3. The codecs of a slice are called one after the other. [type: SharedExternal]
4. `readReusing` clears the given storage before it writes the value, and it owns the storage. It makes the checks of
   `read` or `readLength` in the same order. [code: CRAMByteReader::readFullyReusing] [type: CRAMCodec::readReusing]
   [test: codecs_of_a_slice_share_its_streams]
5. The codecs that are neither external nor Huffman have only their parameters and the position in the stream.
   Whether their constructor fails depends only on the parameters. [code: FactoryEncoding::leaf]

**Argument.** A short borrow of the same handle suffices to construct the external codec again for every operation. By 1
this cannot be observed. The codecs of premise 5 are constructed at binding, for their checks and warnings, and again for
every operation, without the warnings. The Huffman generator consumes the same bits from the shared cursor. The codec
still handles missing streams and unsupported length reads. Compression can borrow a writer's initialized bytes because
the input is immutable for the call and the resulting block owns its payload. By 4 the value of `readReusing` is that of
`read` or `readLength`, whatever the storage held before. A codec that has no use for the storage drops it.

**Limits.** None.

**Tests.** `codecs_of_a_slice_share_its_streams`

**Evidence.** 440,000 cases of up to five series on one core stream and three external ones, with byte and integer
Huffman operations in turn on one stream, end of input, invalid tables, wrong types and absent streams.

### EQH-CRAM-TAGS Tag construction

**Java.**
- `htsjdk/samtools/cram/structure/CRAMCompressionRecord.java`: `CRAMCompressionRecord.<init>:111-249`
- `htsjdk/samtools/cram/structure/ReadTag.java`: `ReadTag.deriveTypeFromValue:193-197`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMCompressionRecord.rs`: `CRAMCompressionRecord::fromSAMRecord`
- `src/main/rust/htsjdk/samtools/cram/structure/ReadTag.rs`: `ReadTag::from_attribute`, `ReadTag::from_value`,
  `ReadTag::derived`, `ReadTag::keyType3Bytes`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** Retained tags have the same order, spelling, binary representation, equality and hash.

**Premises.**

1. `SAMTag::makeStringTag` returns the shared spelling of a key, which always has two characters. [type: ReadTag::from_attribute]
2. The spellings with and without a colon follow from the key and the type, which do not change.
   [code: ReadTag::getKeyAndType] [code: ReadTag::keyType3Bytes]

**Argument.** All binary keys are resolved in the order of the list before any value is converted, as `getAttributes`
does. Then the filters for the read group and the optional tags apply, and the remaining values are copied with the
same derivation of the type. Equality already checks key and type, so it need only check whether the spelling with a
colon exists. Access and hashing make the same spelling on demand. The tags MD and NM, which a decoded record gets, are
made by the same function.

**Limits.** HTSJDK takes `keyType3Bytes` of a decoded tag from its `TagKeyInfo`. Here it follows from key and type. For a
`TagKeyInfo` that a caller has made with another spelling the two differ. The hash of an array is another number, as it
is in another run of Java.

**Tests.** `tags_of_cram_records_are_those_of_the_record`

**Evidence.** Scalar and array tags, hex values, non-ASCII keys, cloning, equality and hashing before and after
accessing the spelling.

### EQH-CRAM-RECORDS Decoded records that are moved

**Java.**
- `htsjdk/samtools/cram/structure/CRAMCompressionRecord.java`: `CRAMCompressionRecord.toSAMRecord:330-381`,
  `CRAMCompressionRecord.resolveQualityScores:434-476`
- `htsjdk/samtools/cram/structure/Container.java`: `Container.getSAMRecords:305-324`
- `htsjdk/samtools/CRAMIterator.java`: `CRAMIterator.next:217-227`, `CRAMIterator.advanceToAlignmentInContainer:173-196`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMCompressionRecord.rs`: `TagIds`,
  `CRAMCompressionRecord::into_sam_record`, `CRAMCompressionRecord::resolveQualityScores`
- `src/main/rust/htsjdk/samtools/CRAMIterator.rs`: `CRAMIterator::restore`, `CRAMIterator::decode`,
  `CRAMIterator::advanceToAlignmentInContainer`, `CRAMIterator::nextRecord`

**Compared with.** The same functions with a copy of each value and each record. Processors: any. Stringency: any.

**Claim.** The iterator returns the same records, in the same order and with the same errors.

**Premises.**

1. `getSAMRecords` drops each decoded record after its conversion. [type: CRAMCompressionRecord::into_sam_record]
2. A record has its index of tags from the beginning, but only `getTagIdsIndex`, `setTagIdsIndex`, the comparison
   and the hash look at it. [code: TagIds] A copy shares it. [code: TagIds::clone]
3. Quality scores change only where all are missing or one of them has the value for a missing score.
   [java: htsjdk/samtools/cram/structure/CRAMCompressionRecord.java: CRAMCompressionRecord.resolveQualityScores:434-476]
4. The records before the cursor can be missing, no others. [code: CRAMIterator::nextRecord]
5. The reference source answers a repeated question as before. [assumed: the source belongs to the caller]
6. Each slice sets its reference region before its records use it, or no slice of the container sets one. [assumed:
   writers give all slices of a container the same kind; a slice that needs no reference sets nothing]
7. The stringency is still that of the first decoding. [assumed: `setValidationStringency` can change it]
8. If a second decoding fails, the container, the records, the cursor and the reference region are those of before the
   call. [code: CRAMIterator::restore]

**Argument.** By 1 nobody can see that a value was moved out of a decoded record. By 2 an index that is made when
somebody asks for it cannot be told from one that was there. By 3 `resolveQualityScores` has nothing to do for scores
without that value. By 4 the cursor never meets a missing record. Only `advanceToAlignmentInContainer` goes back, and it
first puts the missing records in place, by 5 to 7 with the same content. If this decoding fails, the next call
begins by 8 where this one began and decodes again. Without the old region it could take the bases of one contig for
those of another, because a region that could not be read has the new number and the old bases (EQH-CRAM-REFERENCE).

**Limits.** In Java a caller of `next` changes the record that a later `advanceToAlignmentInContainer` finds. Here only
`nextRecordMut` does that, and only as long as `nextRecord` has not returned the record: a record that was given away
is decoded again, without its changes. If the container is decoded again, its warnings appear again. Without premise 5 that call
can return an error of the source that Java does not have; the next call then decodes again. Without premise 6 the
bases, MD and NM of a slice can be taken from another reference region than in Java. Without premise 7 the missing
records come back with the new stringency, and a tag can fail that did not before. The readers of this library
call `advanceToAlignmentInContainer` before they take a record. In both forms `Iterator::next` ends
after an I/O or decoding error, whereas HTSJDK's iterator goes on with the next container if its caller asks again.
`nextRecord` and `nextRecordMut` do the same as HTSJDK here.

**Tests.** `a_container_is_decoded_again_like_at_first`, `a_failed_second_decoding_leaves_no_bases_of_another_contig`

**Evidence.** 12,000 small files, most of them with changed, missing or cut bytes in blocks without a compression,
converted with both forms: the same exit status, output and messages, except for the identity hash of a record in one
warning, which changes from run to run. 9,000 other files, three of four damaged, were read with each stringency, once plainly
and once with up to 12 calls of `advanceToAlignmentInContainer` after records were taken: the same records and errors, and
repeated warnings in the second case. On 2,400 more files, three of four damaged, one open reader answered
up to 16 scans and queries in a row, 34,000 in all and 16,000 of them after an earlier failure of the same reader. HTSJDK gave the
same records and failed after the same record. It did so too for 1,776 scans and queries of 592 files of version 2.1 with one
changed bit in a gzip block. In 45 of these files a block holds fewer bytes than it declares.

### EQH-CRAM-STRETCHES Stretches of a read without features

**Java.**
- `htsjdk/samtools/cram/structure/CRAMRecordReadFeatures.java`: `CRAMRecordReadFeatures.restoreBasesAndTags:535-872`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMRecordReadFeatures.rs`: `plain`, `copy_plain`, `MdState::matches`

**Compared with.** The loop over the bases, which follows and handles all other stretches. Processors: any. Stringency: any.

**Claim.** The bases, the tags MD and NM and the errors are those of the loop.

**Premises.**

1. A stretch is copied only if all of its positions are inside of the reference and of the read, and if all of its
   reference bases are A, C, G, T or N in upper case. [branch: copy_plain]
2. The table for BAM bases maps these five bytes to themselves, and each of them matches itself. [code: bam]
   [entry: EQH-BASE-MASKS]

**Argument.** By 1 no access of the loop fails in the stretch. By 2 the loop writes the reference base and adds 1 to the
run of matches for each position, if MD is still being made. The end of the reference is not reached inside of the
stretch, and the check for it after the stretch is the same.

**Limits.** For a feature at position -2^31 the length of the stretch wraps around. The loop then does nothing, but a copy
would be made if the read and the reference had 2^31 - 1 bases. No Java array can have this length.

**Tests.** `copied_stretches_restore_the_same_bases_and_tags`

### EQH-CRAM-NAMES Name tokenization

**Java.**
- `htsjdk/samtools/cram/compression/nametokenisation/NameTokenisationEncode.java`: `NameTokenisationEncode.tokeniseName:142-245`,
  `NameTokenisationEncode.distributeTokensForPosition:296-390`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/compression/nametokenisation/NameTokenisationEncode.rs`: `Token`, `tokenise`,
  `distribute`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** Borrowed fragments produce the same column streams as Java's tokens, which own their text.

**Premises.**

1. Each complete name keeps its decoded text until the tokens have been distributed. [type: Token]
2. A numeric fragment has at most nine ASCII digits, and the distance to a duplicate fits the checked input size, so
   both fit into an int. [branch: tokenise]
3. Only tokens that `tokenise` has made are distributed. [code: NameTokenisationEncode::compressBuffer]

**Argument.** The first occurrence still supplies the distance to a duplicate. Each fragment keeps its original text for
the next row, including matches and deltas. Storing the integers directly preserves their little-endian bytes. Zero
padding still uses the original width. The order of the columns, the decisions by frequency and the trials of the
compressors are unchanged.

**Limits.** For an unknown type of token HTSJDK throws an exception ("Invalid token type"), and this code panics. By 3
neither can happen.

**Tests.** `names_have_the_token_streams_of_java`

**Evidence.** 34,000 lists of names through both entropy coders: duplicate and empty names, leading zeroes, long runs
of digits, deltas, invalid UTF-8 and incomplete final names.

### EQH-CRAM-CONTEXTS Quality contexts and rANS symbols

**Java.**
- `htsjdk/samtools/cram/compression/fqzcomp/FQZModels.java`: `FQZModels.<init>:22-34`
- `htsjdk/samtools/cram/compression/rans/RANSNx16Encode.java`: `RANSNx16Encode.compressOrder1WayN:208-304`,
  `RANSNx16Encode.buildFrequenciesOrder1:314-330`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/compression/fqzcomp/FQZModels.rs`: `FQZModels::for_block`, `FQZModels::with_quality`
- `src/main/rust/htsjdk/samtools/cram/compression/rans/RANSEncode.rs`: `EncodingTables::buildSymsOrder1`

**Compared with.** Java. Processors: any. Stringency: any.

**Claim.** Deferred initialization preserves all used model states and encoded symbols.

**Premises.**

1. FQZ decoding starts each context with an independent copy of the same byte model, and a context receives no
   update before its first symbol. [java: htsjdk/samtools/cram/compression/fqzcomp/FQZModels.java: FQZModels.<init>:22-34]
2. For order-one Nx16 encoding, the extra row of counts includes the start contexts of all lanes. A zero count means that
   every frequency in that context is zero. [code: RANSNx16Encode::order_one]

**Argument.** Copying the model at the first access gives the same sequence of updates, by induction on the decoded
symbols. Updating the symbols of a row without frequencies would install none. All nonzero frequencies still install
their symbols before use, even when another block previously used the table.

**Limits.** The public constructor of the models still constructs the full array. Tables without the extra row of
counts still visit every context.

**Tests.** `a_used_encoder_writes_like_a_new_one`, `qualities_are_decoded_like_with_all_contexts`

**Evidence.** 34,000 blocks through one reused encoder with varying alphabets, lane counts and transforms; 16,800 quality
blocks, and six damaged copies of each, whose errors and remaining input were compared.

### EQH-SPARSE-BAM Preparing disjoint spans of a BAM overlap query

**Java.**
- `htsjdk/samtools/BAMFileReader.java`: `BAMFileReader`

**Rust.**
- `src/main/rust/htsjdk/samtools/SamReaderFactory.rs`: `SamReaderFactory::open_for_loci`
- `src/main/rust/htsjdk/samtools/SparseBamQuery.rs`: `overlapping`, `frame`, `scan`, `Query::fill`
- `src/main/rust/htsjdk/samtools/BAMRecordCodec.rs`: `BAMRecordCodec::decode_after`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::for_bam_after`

**Compared with.** The synchronous default BAM reader's indexed overlap query. Processors: any. Stringency: STRICT or SILENT.

**Claim.** A single read-only locus query returns the same records in order, with the same lazy fields and first failure.

**Premises.**

1. Reopening the local file reads identical bytes. [assumed: the path and the file are stable during the query]
2. The default reader uses the ordinary record factory, no eager decoding, no record source and no optional
   checksum validation. [code: SamReaderFactory::open_for_loci]
3. The intervals are optimized with positive bounds. Positions in and across accepted spans never decrease.
   [branch: FactorySamReader::query, scan, Query::fill]
4. The caller consumes one query through its first failure or earlier and discards the reader.
   [assumed: the caller obeys the contract of open_for_loci]
5. Jobs return in submission order. [entry: EQH-POOL]

**Argument.** The caller reads the header and obtains the ordinary index span once. A worker starts at the
same virtual offset and stops at the first record boundary at or beyond the end. Both buffered and split
frames have the fields that the existing codec gives them, and may own the handles of the header and
the names that a nonmatch before them had. STRICT validates before filtering. SILENT skips validation. Each interval
strictly before the first start in a span either was passed already or would be passed on this record.
No interval previously passed can meet a later start. The ordinary comparator therefore selects the same
matches. Dropping a nonmatch leaves its tags as lazy as in the ordinary query.

The indexed iterator reads a raw successor before filtering a record and the filtering iterator finds the
next match before releasing the current one. Two successful matches suffice to establish construction.
Three suffice to release the first of them. Exhaustion of all pointers also proves the remaining lookahead.
If a span cannot establish these facts, including a possible early stop, the caller discards all pending
matches, creates the ordinary iterator on the original reader and the same pointers, and skips only matches
already returned. Induction on returned matches gives the same next record or error. No speculative error
is printed. A job retains at most 1024 matches and 512 KiB of their variable data. It refuses a member that
states more than 64 KiB before the size counts for the heap, so the ordinary iterator has all of the heap.

**Limits.** The final stream position is private to this operation. Concurrent replacement or mutation of
the input is unsupported. LENIENT, streams, asynchronous readers and small queries use the ordinary reader.

**Tests.** `results_keep_the_order_of_their_jobs`, `a_query_for_many_loci_is_the_ordinary_query`,
`a_member_with_a_wrong_size_can_be_refused`

**Evidence.** The fingerprint damaged-tag sweep covers all twelve record positions at several points in
an indexed input, with a different bad tag later in the query.

### EQH-VALIDATION-BATCHES Ordered validation of packed BAM frames

**Java.**
- `htsjdk/samtools/SamFileValidator.java`: `SamFileValidator.validateSamRecordsAndQualityFormat:300-384`
- `htsjdk/samtools/util/BlockCompressedInputStream.java`: `BlockCompressedInputStream.processNextBlock:510-546`

**Rust.**
- `src/main/rust/htsjdk/samtools/SamFileValidator.rs`: `SamFileValidator::records`, `SamFileValidator::check_position`, `Checked::pair`
- `src/main/rust/htsjdk/samtools/ValidationBatch.rs`: `Row`, `Checked::check`, `Batch::check`, `Batches::next`
- `src/main/rust/htsjdk/samtools/BAMFileReader.rs`: `BAMFileIterator::start_validation`, `BAMFileIterator::validation_frames`
- `src/main/rust/htsjdk/samtools/BAMRecordCodec.rs`: `BAMRecordCodec::decodeFromBGZF`
- `src/main/rust/htsjdk/samtools/SamReader.rs`: `SamReadIterator::start_validation`
- `src/main/rust/htsjdk/samtools/BinaryTagCodec.rs`: `ScalarTags::validation_nm`
- `src/main/rust/htsjdk/samtools/util/BlockCompressedInputStream.rs`: `InflateJob::run`, `BlockCompressedInputStream::start_validation`
- `src/main/rust/htsjdk/samtools/reference/ReferenceSequenceFileWalker.rs`: `ReferenceSequenceFileWalker::cached`

**Compared with.** The same validator taking one full record at a time. Processors: any. Stringency: SILENT on the reader.

**Claim.** The same ordered diagnoses, reference source calls, validation counts and result, including at an output limit
or a read failure.

**Premises.**

1. A full sequential scan of a regular file, lazy default records, no file source, no custom inflater or sort assertion.
   [branch: BAMFileIterator::start_validation, SamReadIterator::start_validation, BlockCompressedInputStream::start_validation]
2. A stable input and a caller that allows read-ahead and has a no-op progress hook. [assumed: contract of allow_batches]
3. A nonempty dictionary and a sort order other than duplicate. [branch: SamFileValidator::records]
4. The pool returns jobs in submission order. The block reader retains the compressed member for retry.
   [entry: EQH-POOL, EQH-BLOCKS-AHEAD]
5. Only frames satisfying all the field checks use a compact result. [branch: Checked::check, ScalarTags::validation_nm]

**Argument.** The worker accepts an inflated member only on exact length and a matching CRC of the entire destination.
Otherwise the reader retries it in order, with the preceding buffer still current. Thus a damaged block fails or
supplies the same bytes at the same logical read. The first record is already in the iterator. A run of complete
frames with resolvable reference indices cannot fail during lazy construction. Leave the last such frame for the
iterator to install before returning its predecessor. For a split or rejected frame use the ordinary advance.
The queue associates each returned record with its following run, if any. The error or end warning on advance
belongs immediately before the record it would return. Dropping the queue publishes no later event.

For the compact case the flag and coordinate tests exclude every field diagnostic. A single positive M of the
read length consumes exactly SEQ and maps within the contig. A present mate CIGAR on a pair is also one positive
M in bounds. Each score is representable and the one-score star is excluded. Its two extrema give the same
detector state. Distinct scalar keys decode to a sorted list without CG, Long or invalid keys. RG resolves to
its own ID. ASCII E2 and U2 have one byte per code unit and the same length and base tests. For one M there
are no indels and one contiguous comparison against the cached sequence. A batch with a reference uses only
the current contig. At a change the reader first consumes all older rows, then the ordinary NM check decides
whether to advance the walker. No job requests a sequence.

The reader applies the same pair map operations with the same end fields and canonical CIGAR text. File order
uses only the two coordinates or the two names. The reader retains those fields even across full and compact
rows. It emits the possible NM diagnosis after these checks, with the same exception rule for an out-of-order
record. All unproved frames use the original validator in place. The count advances once per completed row.
Ignored errors, output limits, unmatched pairs and the index remain decisions of the reader.

**Limits.** Physical reads can run ahead on the private file. Elapsed times and resource exhaustion are outside
the claim. SAM, CRAM, queries, custom progress hooks and non-native inflation retain ordinary iteration.

**Tests.** `a_batch_finds_what_single_records_find`

**Evidence.** Both ways and HTSJDK on 10,150 random files with damaged records, tags, blocks, indexes and references, and on 260
slices of real files with one damaged block, each with 1, 2, 3, 8 and 16 processors and with four that share no cache.

### EQH-DEFER-COUNTS Deferred counters at cutoff zero

**Java.**
- `htsjdk/samtools/util/SamLocusIterator.java`: `SamLocusIterator.accumulateSamRecord:87-114`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/CountingLocusIterator.rs`: `LocusCounter::defer`

**Compared with.** Direct callbacks in CountingLocusIterator. Processors: any. Stringency: any.

**Claim.** Deferral preserves the records accepted, order of positions and their sizes. Returning to direct
callbacks gives the same pending observations without reapplying the accumulation threshold.

**Premises.**

1. Only a counter at quality cutoff zero can defer. [branch: CountedLocus::accumulate]
2. The nonempty accumulator loses positions only from its head. [entry: EQH-LOCUS-COUNTER]
3. The counter supplies the deferred reads that reach the head in acceptance order, and takes
   responsibility for the counts of positions already emitted. [assumed: contract of LocusCounter::defer]
4. Positions wrap around behind the largest one, and the loci alive span fewer than 2^31 of them, so
   that the wrapped difference of head and block start has the right sign. [branch: Accumulation::extend]

**Argument.** The same aligned-base loop still increments each size. Neither the emission test nor the cap
examines the counter's private counts. On resumption the intersection of a previous block with the pending
suffix begins at the larger of the head and its reference start. Each such base is therefore supplied once,
in order, before the new record, without any size change. An empty accumulator needs no replay.

**Limits.** Deferral is opt-in. A counter breaking premise 3 could lose or repeat counts. Default implementations
keep the direct callbacks.

**Tests.** `deferred_reads_are_counted_once`.

### EQH-BAM-METRIC-BATCH Private batches of BAM frames

**Java.**
- `htsjdk/samtools/BAMFileReader.java`: `BAMFileIterator.next:923-928`, `BAMFileIterator.advance:930-952`
- `htsjdk/samtools/reference/ReferenceSequenceFileWalker.java`: `ReferenceSequenceFileWalker.get:81-107`

**Rust.**
- `src/main/rust/htsjdk/samtools/BAMFileReader.rs`: `RecordBatch`, `RecordBatch::visit`, `RecordBatch::visit_mut`, `BAMFileIterator::take_batch`
- `src/main/rust/htsjdk/samtools/BAMRecordCodec.rs`: `BAMRecordCodec::decode_after`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::for_bam_after`, `SAMRecord::readGroupIndex`, `SAMRecord::sharedReadGroup`
- `src/main/rust/htsjdk/samtools/SamReader.rs`: `SamReadIterator::take_batch`
- `src/main/rust/htsjdk/samtools/reference/ReferenceSequenceFileWalker.rs`: `ReferenceSequenceFileWalker::shared`

**Compared with.** Repeated calls to the ordinary iterator and walker. Processors: any.
Stringency: STRICT or SILENT.

**Claim.** Visiting batches in order, interleaved with ordinary next calls, presents the same
records to a visitor, in order up to its first error or a reader error. The visitor
gets the same reference bytes for a run at one index.

**Premises.**

1. A regular synchronous BAM scan with the default factory has no filter, span, source,
   packed scan or sort checker. [branch: SamReadIterator::take_batch, BAMFileIterator::take_batch]
2. Only complete buffered frames after the current lookahead can be deferred. They have the
   requested reference index, positive bounded lengths and space for the bases.
   [branch: BAMFileIterator::take_batch] [code: BAMRecordCodec::checked_frame]
3. The caller consumes the results in order, releasing only their messages up to failure,
   and abandons the iterator on failure. The inputs remain unchanged.
   [assumed: private scan contract]

**Argument.** The first record already passed validation. Removing k complete frames from
the current buffer advances its offset by exactly the sum of their frame lengths and the
ordinal by k. The ordinary advance then reads the successor, including a split frame,
EOF or an error. Its result and messages travel with the batch. Each deferred frame uses
the same fixed fields, header, ordinal, validation and eager flag. The job decodes
and validates the next frame before visiting the previous one. At the last frame it
releases the boundary messages into the job and checks the saved result before visiting.
Thus failure of the successor still suppresses its predecessor. A miss consumes no bytes.
The walker shares the immutable result of get and retains its own current index.
The mutable callback owns an exclusive borrow of a completed record, which is dropped
on return. Only its handles of the header and of the two names go to a later record, and only
if they are those that this record would clone from the header of the batch. What the callback
replaced is dropped. The immutable callback narrows that borrow.
The shared group handle performs the same string cast and header index lookup as
getReadGroup. Its Arc keeps the exact same immutable group array alive through replay.
No such lookup is used to decide whether a record may enter a batch.

**Limits.** No promise about stream position after abandonment, mutable inputs or custom
factories. A visitor must have no externally visible speculative effects. The lookahead and
one buffer are retained per job, plus storage owned by the visitor.

**Tests.** `metric_batches_keep_bam_lookahead`.

### EQH-GZIP-OUTPUT Parallel compression of one ordinary gzip member

**Java.**
- `htsjdk/samtools/util/IOUtil.java`: `IOUtil.openFileForBufferedWriting:789-792`

**Rust.**
- `src/main/rust/htsjdk/samtools/util/GzipPieces.rs`: `Piece`, `GzipPieces`, `GzipQueue`
- `src/main/rust/htsjdk/samtools/util/IOUtil.rs`: `IOUtil::openFileForBulkWriting`

**Compared with.** A continuous gzip output stream. Processors: any. Stringency: any.

**Claim.** For a successful close, one member decodes to the same input bytes.
For a given encoder, level and input, the file is independent of the number of
workers, the scheduling of jobs and the division of writes. A failed physical
write leaves a prefix. A writer that is given up leaves the header and all full
pieces. Compressed representation and write sizes may change.

**Premises.**

1. Each sink is fresh and has one writer. [assumed: caller contract of GzipQueue::open]
2. DEFLATE matches refer back at most 32768 bytes. A sync flush completes a
   non-final block on a byte boundary. [assumed: RFC 1951 and encoder contract]
3. A job consumes its input and ends with a complete sync marker or the end
   of the raw stream. [error: Piece::compress]

**Argument.** The caller writes one gzip header. Until two full 256 KiB pieces
have arrived, all input belongs to a single job. At that threshold the first
two jobs and every subsequent full job end with a sync flush. At each boundary
the next job starts with exactly the preceding 32 KiB as its dictionary.
Inductively every distance it uses points to the same byte in the decoder's
history. No dictionary bytes enter the output, the CRC or the length.
The last job encodes the suffix, even an empty one, with the sole final block.

Each job starts a fresh encoder. The caller collects results in submission
order and combines the CRC of each prefix with the next CRC using the length
of the appended data. Each such length fits in 32 bits, even after the sum
wraps. The sole trailer contains that combined CRC and the total input length
modulo 2^32, both little endian. After the first failed write to a sink, no
later block or trailer can reach it. Other sinks retain their own state.

**Limits.** Ordinary gzip only. The queue holds at most twice the thread count
in jobs plus a staging buffer per stream. Callers must bound prepared streams.
Each prepared stream holds at most two full pieces and the final job.
Flush waits for submitted full pieces. Only close emits the suffix and trailer.
A write reports a failure of an earlier piece, as soon as it is known. After
the last write, check waits for the full pieces and reports it at any number
of threads.

**Tests.** `one_member_independent_of_write_boundaries`,
`continuous_streams_and_prepared_tails`, `combined_crc_and_length_cross_four_gib`,
`queued_failure_stays_with_its_file`,
`streams_that_alternate_on_one_queue_keep_their_pieces`,
`a_piece_refers_to_the_text_before_it`, `the_first_failure_counts_and_ends_the_file`,
`prepared_full_pieces_wait_for_flush`,
`short_write_then_failure_leaves_a_prefix`,
`an_abandoned_member_keeps_all_full_pieces`,
`a_failed_piece_is_reported_before_the_end`,
`bulk_output_takes_pieces_only_for_a_file`. External tests compare readers
at piece boundaries and inject dictionary, block and checksum errors.
### EQH-DUPLICATE-SORT Private runs and singleton names in the duplicate iterator

**Java.**
- `htsjdk/samtools/DuplicateSetIterator.java`: `DuplicateSetIterator.<init>:72-111`
- `htsjdk/samtools/DuplicateSet.java`: `DuplicateSet.sort:101-125`

**Rust.**
- `src/main/rust/htsjdk/samtools/DuplicateSetIterator.rs`: `DuplicateSetIterator::withOptions`, `DuplicateCodec`
- `src/main/rust/htsjdk/samtools/DuplicateSet.rs`: `DuplicateSet::sort`
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::has_decoded_cigar`

**Compared with.** The same fallible sort with a BAMRecordCodec on the caller. Processors: any. Stringency: any.

**Claim.** The iterator preserves record order, representative, flags, progress positions,
warnings and the first failure while encoding private sort runs on the pool.

**Premises.**

1. Each run uses the supplied header and the default factory. [code: DuplicateSetIterator::withOptions]
2. A worker requires a decoded CIGAR and the ordinary permission to encode ahead. The caller
   handles long CIGARs and bin warnings. [branch: DuplicateSetIterator::withOptions, BAMRecordCodec::encode_ahead]
3. The pool consumes encoded prefixes in run order. [entry: EQH-SPILL-POOL]
4. The logger has a fixed positive interval and no final partial report. [code: DuplicateSetIterator::withOptions]

**Argument.** The comparator, sort limit and merge stay the same. Borrowing the temporary
stream changes neither the BAM fields nor their order. The codec retains one warning flag.
The decoder reads the same length, fixed fields and variable block, leaving lazy fields for
their consumers. A worker observes CIGAR readiness without decoding. It can return an error
at its ordered position but cannot issue the first CIGAR diagnostic. After a refusal the
caller continues at the first unencoded record. Progress still reads each name before adding
the record and counts it only after success. Only a reporting row needs the name after the
move. Set capacity does not affect iteration. In a singleton the checked name either fails
as before or equals itself, so no copy is needed to decide the duplicate flag.

**Limits.** Private run bytes have no public stream observer. Elapsed times and memory reports
can vary. Presorted input bypasses the sorter.

**Tests.** None.

### EQH-CRAM-QUALITY Indexed quality models

**Java.**
- `htsjdk/samtools/cram/compression/range/ByteModel.java`: `ByteModel.modelEncode:109-137`, `ByteModel.modelRenormalize:94-100`
- `htsjdk/samtools/cram/compression/fqzcomp/FQZCompEncode.java`: `FQZCompEncode.getOrCreateQualityModels:45-58`, `FQZCompEncode.compress:129-269`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/compression/fqzcomp/FQZCompEncode.rs`: `QualityModel`, `IndexedModel`, `FQZCompEncode::encode`

**Compared with.** The ordinary ByteModel used by the other alphabets. Processors: any. Stringency: any.

**Claim.** For each quality context the successive arithmetic coding intervals, errors and symbol order are the same.

**Premises.**

1. An indexed context starts with 16 to 63 symbols, each of frequency one. The sentinel fits in slot 63.
   Reuse resets the context to its initial state. [branch: QualityModel::new] [code: IndexedModel::new, QualityModel::reset]
2. Map values are nonnegative. A value outside the alphabet goes through the ordinary failed search, even if a
   malformed reversal brought it into the block from retained storage. [code: Params::build, FQZCompEncode::encode]
3. The maximum total before adding the step is 65519 and the step is 16. [code: IndexedModel::modelEncode]

**Argument.** One block has a single alphabet. Choosing the table representation once therefore
makes the same choice at every lookup. On an alphabet change the new table has only absent entries.
Otherwise all allocated models are reset, including any used before an error. Each lookup initializes
a missing context before its first use. An indexed slot holds just the optional pointer to its model.

Let S(i) be the sum of frequencies starting at rank i. Initially it is the number of symbols
minus i, down to zero. The rank and symbol arrays are inverse permutations. The cumulative frequency is
S(0) minus S(i), and the selected frequency is S(i) minus S(i+1). The coder sees these values before any
update. Raising this frequency adds the step exactly to S(0) through S(i). A 16-element
window into 16 steps followed by 16 zeros starts at max(0, 15-i). It adds the step to exactly the
first min(16, i+1) sums. The remaining loop covers indices 16 through i when present. Even the largest sum fits in
16 bits. When the threshold is exceeded, the reverse scan differences the old sums and accumulates each
frequency rounded up after division by two. The resulting adjacent frequencies decide the same strict
comparison. Exchanging ranks i and i-1 changes only S(i), which decreases by the difference of the frequencies.
Swapping the corresponding entries in both permutations restores the invariant.

**Limits.** Only the private quality encoder uses this representation. Other alphabets, auxiliary models,
the decoder and public model fields retain their ordinary representation.

**Tests.** `a_used_encoder_writes_like_a_new_one`, `qualities_are_decoded_like_with_all_contexts`

### EQH-CRAM-NX16 Lane selection, word refill and single bytes

**Java.**
- `htsjdk/samtools/cram/compression/rans/RANSNx16Encode.java`: `RANSNx16Encode.compressOrder0WayN:121-204`
- `htsjdk/samtools/cram/compression/rans/RANSNx16Decode.java`: `RANSNx16Decode.uncompressOrder0WayN:124-167`,
  `RANSNx16Decode.uncompressOrder1WayN:169-249`, `RANSNx16Decode.decodeRLE:380-400`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/compression/rans/RANSNx16Encode.rs`: `RANSNx16Encode::encode_states`
- `src/main/rust/htsjdk/samtools/cram/compression/rans/RANSNx16Decode.rs`: `RANSNx16Decode::advance`, `Runs::expand`

**Compared with.** The ordinary Nx16 state machine. Processors: any. Stringency: any.

**Claim.** The state sequence, bytes, input position and first failure agree for both orders and both lane counts.

**Premises.**

1. There are four or 32 lanes, including four for compressed order-one tables. [code: RANSNx16Params::getNumInterleavedRANSStates, RANSNx16Encode::order_one]
2. The cursor addresses an immutable slice of at most the signed 32-bit maximum length. A word is available
   only when both bytes are present. [code: Source::new] [branch: RANSNx16Decode::advance]
3. Each run begins before the end of the output or expansion stops. [branch: Runs::expand]

**Argument.** Masking the index by the lane count minus one gives its remainder modulo that power of two.
The decoder checks the speculative prefix and symbol index before looking at the next word. If the state
needs a refill, combining the two bytes in little-endian order and appending them gives the original state
transition and advances the cursor by two. Otherwise neither state nor position depends on the word. With
fewer than two bytes left the original bytewise function decides whether an error occurs and at which byte.
A symbol without metadata used to fill a run of length one. A single store advances the output by the same
amount and leaves the metadata cursor alone.

**Limits.** The lookahead is confined to a memory slice. It performs no additional input operation.
The speculative decoding restrictions of EQH-CRAM-AHEAD still apply.

**Tests.** `a_used_encoder_writes_like_a_new_one`, `the_pool_decodes_without_looking_up_reference_bases`

### EQH-CRAM-OUTPUT External series in the record writer

**Java.**
- `htsjdk/samtools/cram/encoding/writer/CramRecordWriter.java`: `CramRecordWriter.writeCRAMRecord:171-303`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/encoding/EncodingFactory.rs`: `SeriesWriter`
- `src/main/rust/htsjdk/samtools/cram/encoding/writer/CramRecordWriter.rs`: `Writers`

**Compared with.** Binding and writing each value with FactoryCodec. Processors: any. Stringency: any.

**Claim.** Each stream receives the same bytes in the same order through the last successful field, including
partial output before an error.

**Premises.**

1. The constructor has resolved and checked every descriptor in order. [code: CramRecordWriter::new]
2. A direct writer needs a supported external encoding and its output handle. The remaining cases, including a
   missing handle, use the ordinary codec. [branch: SeriesWriter::bind]
3. The handles refer to in-memory byte writers. No other operation accesses the writer between consecutive
   bases of one record. [type: SeriesWriter] [code: Writers::record]

**Argument.** The direct writer clones the handle selected by the descriptor, so aliases still advance the
same buffer. External integers use the same ITF8 writer, and casting a byte through a signed byte preserves
its low eight bits. The array writer appends the borrowed bytes and the stop codec still appends its own
delimiter. A contiguous run of external bases has no intermediate field or fallible stream operation.
Appending the whole slice has the same effect as appending its bytes in turn. Other base encodings still
receive one byte per call. A descriptor that resolves to an array for a scalar still fails the same cast.
No tag, feature or validation moves across any other field.

**Limits.** Only fixed series and the quality array use these bindings. EQH-CRAM-INT-TAGS covers the
separate fast path for integer tags. The memory argument concerns successful allocations.

**Tests.** `the_pool_does_not_change_a_cram_file`, `codecs_of_a_slice_share_its_streams`

### EQH-CRAM-INTERVAL Quality interval arithmetic

**Java.**
- `htsjdk/samtools/cram/compression/range/RangeCoder.java`: `RangeCoder.rangeEncode:111-127`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/compression/range/RangeCoder.rs`: `RangeCoder::encodeQuality`

**Compared with.** RangeCoder::rangeEncode. Processors: any. Stringency: any.

**Claim.** The low word, range, carry, emitted bytes and first error agree after each interval.

**Premises.**

1. The total is positive and fits in 16 bits. The chosen frequency is positive and the cumulative
   frequency plus this frequency is at most the total. [code: IndexedModel::modelEncode]
2. The range starts at the unsigned 32-bit maximum. Each successful interval ends with a range of
   at least 2^24 and a low word of at most 32 bits. [code: RangeCoder::new, RangeCoder::rangeEncode, RangeCoder::rangeShiftLow]

**Argument.** Dividing the positive range by the total gives the same positive quotient in both widths.
Multiplication by either frequency cannot exceed the original range. Adding the cumulative product to
the low word wraps once exactly when the masked result is smaller than the old low word. The carry
remains set until the ordinary shift clears it. Each shift starts below 2^24 and multiplies by 256,
so the range stays within 32 bits. The same shifts emit the same bytes in order through any failure.

**Limits.** This entry depends on EQH-CRAM-QUALITY. Other models retain the general arithmetic and
its error handling.

**Tests.** `a_used_encoder_writes_like_a_new_one`, `qualities_are_decoded_like_with_all_contexts`

### EQH-CRAM-STAGING Record storage across slice entries

**Java.**
- `htsjdk/samtools/cram/build/SliceFactory.java`: `SliceFactory.createNewSliceEntry:94-100`, `SliceFactory.createSlices:131-148`
- `htsjdk/samtools/cram/structure/CRAMCompressionRecord.java`: `CRAMCompressionRecord.<init>:111-249`

**Rust.**
- `src/main/rust/htsjdk/samtools/SAMRecord.rs`: `SAMRecord::cram_scalars`
- `src/main/rust/htsjdk/samtools/BinaryTagCodec.rs`: `ScalarTags::ordered_scalars`
- `src/main/rust/htsjdk/samtools/cram/build/SliceFactory.rs`: `SliceStaging::add_entry`
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMCompressionRecord.rs`: `CRAMCompressionRecord::from_window`

**Compared with.** Converting into a separate list and appending it on success. Processors: any. Stringency: any.

**Claim.** The visible records, entry boundaries, counter, cache updates and first error agree at every return.

**Premises.**

1. The factory has exclusive access to its vector throughout conversion. Only the part up to its length
   contains records. [type: SliceStaging::add_entry]
2. No entry boundary is added before every record and the context succeed. The old prefix survives any
   returned error. [code: SliceStaging::add_entry]
3. The binary attribute list and tag spellings are stable during conversion.
   [code: CRAMCompressionRecord::from_window] [entry: EQH-CRAM-TAGS]
4. The callback has completed and the checked scalar index has unique keys, no CG and no arrays.
   [branch: SAMRecord::cram_scalars] [entry: EQH-PACKED-TAGS]

**Argument.** Save the old length. After each successful conversion the suffix is exactly the local
list that would have been appended. A returned error drops that suffix. The visits to the region and
the consumption of previous answers stay in the same order. A successful entry adds its saved start,
including for an empty suffix. The next entry again starts numbering at the original counter. The ordinary first pass resolves all attribute names before deriving types. For
checked scalars, testing the full key range first excludes every name error. In ascending
binary key order the writer then uses the same scalar decoder as the list for each retained
field. The RG, NM and MD predicates are identical. An ASCII MD value can be compared directly
without allocating a string. Missing MD, an empty list and a nonempty list with every tag
removed keep their original meanings. Invalid names and non-scalar cases take the list path. After successful serialization the factory clears the
records and starts. Its next append overwrites unoccupied storage. Jobs that own their own vectors
share no scratch space with this factory.

**Limits.** Capacity and allocation failure are outside the comparison. Record storage grows with the
largest staged batch. Dropping the records also releases their handles to variable-length data.

**Tests.** `the_pool_does_not_change_a_cram_file`, `tags_of_cram_records_are_those_of_the_record`

**Evidence.** Compared serialized blocks of fresh and reused factories after conversion and context errors.

### EQH-CRAM-DICTIONARY Tag dictionary rows

**Java.**
- `htsjdk/samtools/cram/build/CompressionHeaderFactory.java`: `CompressionHeaderFactory.buildTagIdDictionary:175-246`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/build/CompressionHeaderFactory.rs`: `tag_dictionary`

**Compared with.** Formatting each key with its type and allocating a row per record. Processors: any. Stringency: any.

**Claim.** The signed byte rows, discovery order of IDs, sorted records and shared counters are unchanged.

**Premises.**

1. The formatted spelling concatenates the key and the type. [code: ReadTag::keyType3Bytes]
2. Every record begins with an empty scratch row. Inserting a distinct row transfers its storage to the map.
   [code: tag_dictionary]

**Argument.** Encoding the two strings in sequence gives the same UTF-16 units as encoding their
concatenation. Taking three units still fails at the first missing one. Their low bytes form the same
key in the length-first ordering, even if a caller has edited the integer ID. A hit uses the existing
counter and leaves only the search key to be cleared. A miss moves that key into the map. The sort,
ID insertions, counter increments and final enumeration keep their order.

**Limits.** One scratch row can live until the end of the dictionary pass. Its capacity depends on the
number of tags in a record. The comparison assumes successful allocation.

**Tests.** `the_pool_does_not_change_a_cram_file`, `tags_of_cram_records_are_those_of_the_record`

### EQH-CRAM-INT-TAGS Fixed-width integer tags

**Java.**
- `htsjdk/samtools/cram/encoding/writer/CramRecordWriter.java`: `CramRecordWriter.writeCRAMRecord:171-303`
- `htsjdk/samtools/cram/structure/ReadTag.java`: `ReadTag.writeSingleValue:324-380`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/encoding/EncodingFactory.rs`: `FixedTag`
- `src/main/rust/htsjdk/samtools/cram/encoding/writer/CramRecordWriter.rs`: `TagWriter`, `Writers`

**Compared with.** Serializing the tag value and calling its composite codec. Processors: any. Stringency: any.

**Claim.** Core and external positions, emitted bytes and errors agree after each tag.

**Premises.**

1. Both streams exist and the descriptor pairs a one-symbol, zero-bit Huffman length with an external byte
   array. The ordinary codec was constructed successfully. [branch: FixedTag::bind] [code: Writers::bind]
2. The value is an Integer and its type has the exact length in the alphabet.
   [branch: Writers::record, FixedTag::write_integer]
3. The writer owns the streams. No borrow of the core or external buffer persists across fields.
   [entry: EQH-CRAM-OUTPUT]

**Argument.** The only accepted length costs zero bits and leaves even a partial core byte unchanged.
The low one, two or four bytes of the integer in little-endian order are precisely the bytes for
c/C, s/S or i. The handle selected by the inner descriptor advances the same external buffer, including
when another field shares it. All remaining values go through the original conversion, lookup check and
codec in that order. Looking up the handle earlier has no side effect.

**Limits.** Applies to the in-memory slice writer. The general codec remains responsible for custom
lengths, cast errors, missing streams and any tag with a different representation.

**Tests.** `the_pool_does_not_change_a_cram_file`, `codecs_of_a_slice_share_its_streams`

**Evidence.** Compared the direct and general writers with a partially filled core byte, mismatched
widths, absent core, negative integers and all integer width boundaries.

### EQH-CRAM-MATCHES Identical aligned runs

**Java.**
- `htsjdk/samtools/cram/structure/CRAMRecordReadFeatures.java`: `CRAMRecordReadFeatures.addMismatchReadFeatures:175-206`
- `htsjdk/samtools/cram/structure/CRAMCompressionRecord.java`: `CRAMCompressionRecord.<init>:111-249`

**Rust.**
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMRecordReadFeatures.rs`: `exact_run`
- `src/main/rust/htsjdk/samtools/cram/structure/CRAMCompressionRecord.rs`: `calculate_md_nm`

**Compared with.** Testing each aligned base separately. Processors: any. Stringency: any.

**Claim.** Features, positions, MD, NM and the first conversion error agree.

**Premises.**

1. Both entire ranges exist, with positive length and no overflow in their signed positions. Bytes match
   exactly. [branch: exact_run]
2. The original read was validated against the 127-entry normalization table before the MD calculation.
   [code: CRAMCompressionRecord::from_window, normalize]

**Argument.** In the feature pass every byte comparison succeeds, so no feature or quality is accessed
for a mismatch. In the MD pass a matching reference byte inherits the valid range of the read byte.
Equality implies equal symbols, even for an ambiguous base. Each iteration advances both positions
and the match count by one and leaves the edit count and MD string alone. Adding the length with wrapping
arithmetic gives the same result. The scalar path also checks the range before using literal equality.

**Limits.** Any incomplete, differing or out-of-range run uses the original ordered checks. These
comparisons operate on slices already supplied by the reference region.

**Tests.** `tags_of_cram_records_are_those_of_the_record`, `the_pool_does_not_change_a_cram_file`
