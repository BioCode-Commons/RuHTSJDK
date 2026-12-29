<!-- Rules without a module of their own, clean-room unit 09: buffering of java.io and java.util.zip streams. The module of unit 09b, whose own
rules follow below, is written from them. Rules for classes that it does not have, such as InputStreamReader and
DeflaterOutputStream, are cited by the readers and writers of the library and of its users. The part between the lines is the
author's model document (MODEL.md in comments). `evidence/`, `probe/` and REPORT.md belong to the evidence archive of the
project, which is not part of this repository. -->

---

# IO17-1

Use the API contracts for method meanings, charset names, byte/character distinction, EOF, exception categories, close and skip/mark support. No destructor effects. Rust Read EOF is 0 for a nonempty request. A supplied Input exposes the additional observable operations. Output supplies explicit close. The observers in probe/ use the following event codes.

## Input rules

I1. ReadCases (read), modes 0 and 6. A positive number is a requested byte count, -2 is available, -3 close. Brackets give the client request. -10 minus the result precedes -100000000 minus availability or readiness. Mode 0 first asks 8192 for a small request, mode 6 asks 32768. Consume saved bytes, otherwise read directly at or above capacity and refill a full buffer below capacity. After partial delivery check source availability before continuing. Report the sum of saved and source bytes (BufferedInputStream contract). Modes 1 and 2 pass through, with pushback bytes first per PushbackInputStream contract.

I2. Mode 3. Fetch 8192 bytes at a time, consume complete characters up to the requested count. If a nonempty partial result would require a refill, continue only with available input. No available call before the first byte. For a request of one unit the n=1,2 rows distinguish a two-unit attempt with the second held in reserve. Ready if a unit or byte remains, otherwise query availability. Use Unicode UTF-8/UTF-16, ISO-8859-1 and US-ASCII contracts.

I3. Modes 4, 5, 7 and 8. Add an 8192-unit (or requested) buffer with the same bypass and short return rule as I1, using ready on the character source. For lines, scan buffered data for LF or CR. After CR defer testing for a following LF until another read or readiness check. The final CR trace in read shows two availability checks on ready, including at EOF. No line after a terminal separator. LineNumberReader bulk reads as for BufferedReader, with line accounting per API.

I9 (added later, by a separate observation). On Java 17, `InputStream.readAllBytes()` asks for 8192 bytes, then the unfilled part after a short read.
To repeat the observation, subclass `InputStream` with `read()` throwing `AssertionError`. In
`read(byte[] b, int off, int len)`, record `len`, return 0 for a zero request and -1 at EOF.
Otherwise return the minimum of `len`, the remaining bytes and a cap, subtracting that many bytes.
Call `readAllBytes()` on each fresh stream and check the returned size. The request lengths were

| Input bytes | Cap 8192 | Cap 3000 |
|---|---|---|
| 0 | 8192 | 8192 |
| 8191 | 8192, 1 | 8192, 5192, 2192, 1 |
| 8192 | 8192, 0, 8192 | 8192, 5192, 2192, 0, 8192 |
| 8193 | 8192, 0, 8192, 8191 | 8192, 5192, 2192, 0, 8192, 8191 |
| 17000 | 8192, 0, 8192, 0, 8192, 7576 | 8192, 5192, 2192, 0, 8192, 5192, 2192, 0, 8192, 7576 |

## Output rules

O1. Writes (writes), -100 through -105 delimit client calls in op order, -2 flush, -3 close, nonnegative lengths followed by position/value pairs for each non-a byte. Mode 0 bypasses at 8192 or larger (mode 8 explicit 32768). Smaller blocks use the capacity, sending the previous residue only if the next block would overflow. Flush sends residue then flush, close flushes and closes. Mode 1 passes even empty arrays and flushes before close. Mode 13 is the raw output control.

O2. Mode 2 at 8191/8192/8193 and Unicode i0..7. Buffer encoded bytes through exactly 8192. Emit before the next encoded character would exceed that space. Unicode scalar encoding per Unicode and Charset. Substitute one question mark per malformed or unrepresentable scalar. A terminal high surrogate survives flush and may pair on a later write. Close resolves it then flushes and closes. FileWriter uses this writer's contract.

O3. Modes 3/4/6/7/12. Buffer characters first, capacity 8192 or explicit. Send a whole character array directly if at least capacity after handing on any pending text. For string input fill in blocks, sending each full block immediately. Line break LF. PrintWriter adds printing. Modes 5/9 forward byte arrays, print characters by draining the encoder after each print, auto-flush after each forwarded array and again for a printed LF. Flush then close. Use API print error flag semantics.

## Compression

Z1. Zipped (zip). Here -1 is a single read, -4 successful construction, -100 minus produced length followed by bytes and -10 minus availability. Read gzip magic, method and flags singly, skip six header bytes in bulk repeating short reads. Parse flagged fields per RFC 1952. Body requests 512 or the supplied size. Decode RFC 1951, returning when the requested output fills or a compressed chunk runs out after producing output. Otherwise refill. RFC 1950 for InflaterInputStream. Available 1 until stream end recognized, then 0, including subsequent gzip members in the concatenation traces.

Z2. Zipped truncation and substitution rows give error classes and messages. Truncated header/trailer gives EOF with null message. Body depletion gives EOF with Unexpected end of ZLIB input stream. Structural failures are ZipException. Deliver final body data before testing gzip CRC and length. Read trailer from unused bytes, then single reads. Try another header even at clean EOF. Ignore a failed following header. Empty members give no output. Repeat successful headers. Stop comparison at first exception.

Z3. Writes modes 10/11. Gzip emits the shown ten header bytes at construction and appends CRC32 and input length (little endian per RFC 1952) to final compressed data. Deflater format per RFC 1950. Ordinary flush forwards flush, close finishes then closes without a lower flush. The default stand-alone compressor may use RFC 1951 stored blocks under the class fallback in the specification.

I4. Edges (edges). With a mark, retain the consumed data and grow capacity by doubling up to the mark limit (4,4,2 then 10 in m0). Skip consumes buffered data first, refilling if marked. Pushback rejects reset. Data streams forward mark/reset and skip. Incomplete UTF-8 bytes stay for the next fetch (requests 8191,8190,8189); do not split a surrogate pair into the last one slot of a multi-unit decode. The invalid size and closed-stream diagnostics come from this probe as well. O3 array bypass also checked by case0.

Z4. Implementation choices for Z1. RFC 1951 sections 3.2.3–7 define the stored, fixed and dynamic blocks, the length/distance alphabets, code order, 32 KiB history and overlapping copy. Decode one token at a time. When bits run out retain a partial token for a later chunk. Detect end-of-block even if the client buffer is exactly full (zip, 26-byte member with size 4). The zipfull diagnostic inventory supplies the error strings. For the gzip header CRC, optional name/comment/extra and trailer use RFC 1952 section 2.3.1. Use the polynomial from the RFC, and Adler-32 per RFC 1950 for wrapped data. Discard consumed compressed data at each fetch.

Z5. Pieces with s=1,4,8,9,15,16,512 and compressible controls in writes. Partition each compression response into pieces of at most s bytes. Attach the entire gzip trailer to the final partial piece only when it fits, otherwise send eight bytes separately. Writes with empty data produce no response. Pieces full provides the compressed bytes separately via public Deflater for the tests. The caller may supply such a codec to avoid any dependence on the stand-alone choice of stored blocks.

Z6. ZipEdges extra=127/128/129/256/512/723 establishes a maximum request of 128 bytes when skipping the header extension, independent of the 512-byte body size. In More, dynamic blocks with an empty code-length alphabet first fail for missing end-of-block at 46 bytes (10 header + ceil((29+258)/8)). Model one bit per zero width until all announced widths have been consumed. Before then report body EOF. More also supplies the pushback overflow, invalid reset, finished compressor and zlib method diagnostics. Z7. CompressionEdge swept six lengths near 4 MiB. At 4215277 the Deflater response with a 65536-byte destination is delivered across two different writes with 512. For this reason the supplied codec must use the same destination capacity as the stream and stop on needsInput. Finish continues through finished. Compare independent Deflater output with the gzip stream's observed piece boundaries.

O4. WriterEdges for 8190/8191/8192 and ISO-8859-1. Before accepting another UTF-16 unit, even a pending high surrogate, drain a full byte buffer in that charset. UTF-8 and ASCII defer draining for a terminal high surrogate. WriterEdges also shows FileWriter matching O2, the three buffered file stacks matching O3, and raw Files output passing through. The Files charset adapters report coding exceptions in the observed templates.
I5. More (hex rows) shows one replacement for the prefix of an encoded surrogate including the second byte and a continuation byte if present. Other tested malformed prefixes use the standard UTF-8 invalid subsequence length.

P1. The speed probe in evidence/bench shows overhead for short reads and writes. As a representation choice within I1/O1 use a direct copy for exact reads already satisfied by the saved bytes, and for write_all that fits a non-bypass block. For O3 a run of ASCII strings may stay as bytes in the character buffer, since each byte represents one UTF-16 unit and encodes as itself for the three charsets (Unicode and Charset). Expand that storage on the first non-ASCII or array write, or send it to O2 when full. Keep the same O2 surrogate decision at that boundary.

P2. Under I3, screen 16 UTF-16 units at a time for either terminator, preserving first occurrence. Under P1, move a plain ASCII block into an empty encoder by exchanging buffer ownership. A full encoder drains before the next ASCII block, just as in O2. These are storage and scan optimizations only.

P3. Unicode bounds each valid string's UTF-16 length by its UTF-8 byte length. If even the byte count is below the next character-buffer boundary, defer the ASCII check by retaining valid UTF-8 text. Before crossing a boundary, merging with a UTF-16 array or draining, expand non-ASCII text to UTF-16. No change to O3 delivery decisions. When staging text, the units still form complete scalars.

I6. Operations (ops). Plain InputStream skip asks for at most 2048 bytes per read. Buffered and pushback byte streams delegate with no saved data. For InputStreamReader skipping by reads of up to 8192 units matches the observed refill and readiness pattern. BufferedReader skip consumes its character buffer directly, including a deferred LF, refilling at capacity and continuing to EOF without ready checks. Compare skip 4 with skip 3 at 8193 and 10000. O5. The close rows show one close even when called twice. The surrogate rows confirm replacement at close and the two automatic flushes in mode 9.

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2, Linux x86-64. A Rust implementation of the rules and the JVM gave the same 10,241,055
traces: every call to the stream below with its size, every result, and the first exception.

| Comparison | Cases |
|---|---:|
| One write of 0 to 70,000 bytes or characters, then nothing, `flush` or `close` | 1,806,042 |
| Mixed writes | 1,800,000 |
| Characters of several bytes and surrogate pairs at the buffer's end, three charsets | 1,966,248 |
| Reads of 0 to 70,000, with `available` and `ready` | 1,512,027 |
| CR, LF and CRLF at every place of the buffer | 442,395 |
| Mixed reads of characters and lines | 135,000 |
| Gzip and zlib input, whole, truncated and damaged | 2,579,343 |

Not covered: what follows after the first exception, pipes, full disks. The bytes of compressed output are those of the
compressor, not of these rules.

## Provenance: the author's own statement

From the author's report, without its remarks on the working environment. The full report is in the evidence archive.

### Documents

Offline public references used from knowledge of the [java.io classes](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/io/package-summary.html), [Files](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/nio/file/Files.html), [java.util.zip classes](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/zip/package-summary.html), [Charset](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/nio/charset/Charset.html), [Unicode chapter 3](https://www.unicode.org/versions/Unicode13.0.0/ch03.pdf), [RFC 1950](https://www.rfc-editor.org/rfc/rfc1950), [RFC 1951](https://www.rfc-editor.org/rfc/rfc1951) and [RFC 1952](https://www.rfc-editor.org/rfc/rfc1952). No pages opened or closed.

From the common report of units 09 to 12: No product files or JDK implementation material were used.

<!-- Rules of `src/stream_buffering/`, clean-room unit 09b: stream classes of java.io and java.util.zip. The part between the lines is the
author's model document (MODEL.md in comments). `evidence/`, `probe/` and REPORT.md belong to the evidence archive of the
project, which is not part of this repository. -->

---

# Unit 09b: rules

The rules I1-I6, O1-O5, Z1-Z7, P1-P3 are those of unit 09 (above). This page has the rules added or made more precise here, each with the
probe that shows it. Every rule is also covered by a fingerprint comparison (REPORT.md). Evidence is in `evidence/`; `probe/run.sh` repeats all of it.

| Item | Rules used |
|---|---|
| 3.1 constants | I1, I2, I3, O1, O2, O3 (8192); Z1 (512 in); Z5, Z7 (512 out); Z3 (header) |
| 3.2 `Available` | I1, I2; provided `skip` = I6 |
| 3.3 `GzipInput` | Z1, Z2, Z6 + **Z8, Z9, Z10**, addition to Z2 |
| 3.4 `BufferedInput` | I1, I4, P1 + **I7, I8** |
| 3.5 `TextOutput` | O2, O3, P2, P3 + **O6, O7** |
| 3.6 `read_lines` | I2, I3, I4, I5 + **L1 to L6** |
| 3.7 `read_line` | I3 (`\n`, `\r`, `\r\n`; the `\n` behind a `\r` is skipped by the next call) |

## Compressed input (gzip-explore.txt; messages in gzip-1.bin.err)

- **Z2, addition.** Any failure in a further header (end, wrong bytes, wrong header checksum, IOException of the source) ends the data without an exception;
  later reads return -1 and do not touch the source. A `read` of length 0 at the end returns -1 in Java; `Read` can only say 0.
- **Z8.** `skip(n)` reads and drops pieces (at most 512) until `n` bytes or the end are reached. The size of the pieces is not visible at the source, so the
  provided `skip` (pieces of 2048) is used: with pieces of 100, 512 and 2048 the 351,936 cases of suite 2 are the same.
- **Z9.** Trailer: the 4 bytes of the checksum are read and compared before the 4 bytes of the length are read. Both failures are "Corrupt GZIP trailer".
  Bytes come from the held rest first, then one by one from the source. After a failure the held bytes are still held, and the next `read` tries again.
- **Z10.** Header: both magic bytes are read before "Not in GZIP format". Then method, flags, 6 bytes skipped (a short answer: the request is repeated for the
  remainder), FEXTRA (2 single length bytes, then Z6), FNAME, FCOMMENT (single bytes up to 0), FHCRC (low 16 bits of the CRC-32 of all header bytes before
  it, else "Corrupt GZIP header"). FTEXT and the reserved bits have no effect.

## Buffered input (buffered-explore.txt, buffered-available.txt)

- **I7, marks.** With a mark, a refill asks only for the free rest of the buffer. If there is none: bytes before the mark are dropped to make room; if the mark is
  at the start and the capacity is below the limit, the capacity becomes min(2 x capacity, limit), and stays so later; otherwise the mark is given up.
  The buffer is bypassed only without a mark, with nothing held and a request of at least the capacity.
- **I4, addition.** `skip` takes held bytes only, even if fewer than asked for. With nothing held: without a mark the source's `skip(n)` is called, with a mark
  the buffer is filled first. `skip(0)` calls nothing. `available()` is held + source, at most 2^31-1.
- **I8, `pos` and `count`** (read by a subclass; position.txt). Reads that bypass the buffer and skips of the source leave both fields as they were, so
  `change_position` can move back to bytes that lie before the bypassed ones. A refill without a mark first sets both to 0, and they stay 0 if it finds the end
  or fails; with a mark they stay as they were at the end.

## Text output (text-explore.txt, text-room.txt, half-explore.txt)

- **O6, failed writes.** If the write of n encoded bytes fails, these bytes are lost; the characters stay in the BufferedWriter, which stays full, and the
  rest of the string is lost. The next block then has room for n bytes only, until the next write; a `flush()` with nothing encoded does not restore it.
  `close()`: hand on the characters; close the encoder whatever came of that (pending half as `?`, write, flush; an error skips the rest); close the sink always. The first error is thrown.
- **O7, halves.** A character of two UTF-16 units can be cut by the full buffer (O3). If an error loses one half: a first half followed by other text becomes `?`,
  and is forgotten only when the character behind it was accepted; a second half without its first becomes `?`.

## Files.lines in UTF-8 (lines-explore.txt, malformed.txt, full-decode.txt, default-file.txt)

Observed on `Files.lines(path)` itself, with a user-supplied FileSystemProvider (`probe/OneFile.java`). It makes one call, `newInputStream` without options, and
closes the stream when it is closed. `Files.newBufferedReader(path)` makes the same calls on the source.

- **L1.** Up to 8192 bytes are held; each request asks for 8192 minus the held bytes of an incomplete character (8191, 8190, 8189). One fill of the reader decodes until 8192 UTF-16
  units are there or, once it has some, until `available()` is 0. A pair does not go into the last single unit. Lines are delivered after the fill
  that shows their end; `\n` after `\r` is skipped, also across fills. The last line without an end comes after a request that found the end, and one more request follows it.
- **L2.** A failure (source or malformed input) loses everything decoded in the same fill, so complete lines before it can be missing.
- **L3.** An IOException of `available()` counts as "nothing available".
- **L4, lengths.** Those of the maximal subparts in Unicode table 3-7 (1, 2 or 3), except encoded surrogates: `ed a0..bf` is incomplete, with a continuation byte behind it
  the length is 3, with another byte 2. Incomplete at the end of the data: the number of bytes that are left (1 to 3).
- **L5, full output.** Malformed input directly behind the last character of a full fill is reported at once if the decoder sees it without needing room, otherwise by the next fill,
  so that the lines of the full one are still delivered. Room needed: 1 unit for lead `c2..df` and for lead `e0..ef` with length 2 or 3; 2 units for lead `f0..f4` with
  length 3; none for all others.
- **L6, ordinary files.** On a path of the default file system `Files.lines` gives the lines and the failure of a source whose `available()` is always 0
  (6000 of 6000 files), not those of the true `available()` (4522 of 6000), which are those of `Files.newBufferedReader` on that file. Hence `NoneAvailable` for them.
  The two differ only in the lines delivered before a failure. The requests made on an ordinary file cannot be observed this way.

## Choices without influence on the results

- Characters are kept in UTF-8 and counted in UTF-16 units only near a full buffer (P3); full ASCII buffers are exchanged (P2).
- `read_line` and `read_lines` find line ends with a test of 32 bytes at a time, then of 8.
- The rare paths (`BufferedInput::fill`, `TextOutput::write_counted`) are `#[cold]`, so that the frequent ones stay small enough to be inlined.
- One inflater serves all members of a file, and nothing is allocated per member.

---

## What was compared with the JVM: the module

Reference: Temurin 17.0.21.1+2, Linux x86-64. A case is one seeded sequence of calls. Compared are every call that
reaches the source or the sink, every result, all data, and the class and message of the exceptions, as a fingerprint
of 64 bits.

| Item | Cases | Differences |
|---|---:|---:|
| `GzipInput`: 1,500 small files cut and damaged at every byte, several members, failing sources, buffers of 1 to 65,536 | 1,055,808 | 0 |
| `BufferedInput`: read, skip, mark, reset, `available`, `change_position` | 1,200,000 | 0 |
| `TextOutput`: characters of 1 to 4 bytes at the borders of the buffers, 600,000 with failing sinks, four ways to end | 1,912,896 | 0 |
| `read_lines` against `Files.lines` over a user-supplied provider | 750,000 | 0 |
| `read_line` | 1,000,000 | 0 |

Not covered: `read_line` with a failing source, members of more than 4 GiB, more than two calls after the first
exception of a gzip stream, and the requests that `Files.lines` makes to an ordinary file (its lines and failures were
compared in 6,000 files). A `read` of length 0 at the end of gzip data gives -1 in Java and 0 here. `TextOutput` equals
a `FileWriter` only if the default charset is UTF-8.

## Provenance: the author's own statement

From the author's report, without its remarks on the working environment. The full report is in the evidence archive.

### Changed after the comparison

- `mod.rs`, `gzip_input.rs`: the helper `skip_by_reading` and the `skip` of `GzipInput` are gone; the provided `Available::skip` does the same (Z8). New modules, unit tests. `buffered_input.rs` is unchanged.
- `text_output.rs`: `#[cold]` on `write_counted` (reason above). All suites were repeated.

### Notes on the interface

- `Inflate` has `update_crc` and `take_crc`, not one function `crc32(crc, bytes)`: the `Crc` of flate2 cannot start from a given value.
- `End` has the variant `SourceFailed`: Java hides an exception of the source in a further header, too.
- `Available` has a provided `skip`; `NoneAvailable<R>` is the adapter for sources without `available`. `skip` and `available` of `BufferedInput` need `use Available`.

### Documents

Used from knowledge, offline: API of [java.io](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/io/package-summary.html),
[java.nio.file.Files](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/nio/file/Files.html), [java.util.zip](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/zip/package-summary.html);
[RFC 1951](https://www.rfc-editor.org/rfc/rfc1951), [RFC 1952](https://www.rfc-editor.org/rfc/rfc1952); [Unicode, chapter 3](https://www.unicode.org/versions/latest/core-spec/chapter-3/), table 3-7. Read: sources of flate2 and zlib-rs (approved
crate), HTSJDK `SeekableBufferedStream.java` (named by the interface), and the rules of unit 09. No page had to be closed, and no OpenJDK source or bytecode was opened.
