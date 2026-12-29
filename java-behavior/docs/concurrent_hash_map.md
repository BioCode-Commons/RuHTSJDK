<!-- Rules of `src/concurrent_hash_map/`, clean-room unit 03: iteration order of java.util.concurrent.ConcurrentHashMap. The part between the lines is the
author's model document (MODEL.md in comments). `evidence/`, `probe/` and REPORT.md belong to the evidence archive of the
project, which is not part of this repository. -->

---

# CHM-order-03 / 1

This is an observational model of a quiescent Temurin 17 map. A width, a group
and its direction are variables in this model. No representation inside the JVM
was inspected. Javadoc gives the public map semantics and leaves iteration order
unspecified. The empirical rules predict one runtime's behaviour.

## Observations

Each reference below names the program in `probe/` and the lines or fields
in `evidence/<tag>-{a,b,c,int}/stdout`. The regular four variants use three fresh JVMs
and an interpreted JVM, changing heap, processor count, language and time zone.
The command, date, JVM version and checksums are alongside each output.

* E1, Observe (obs), P, E, M. Insert individual bits in descending order, then
  zero. For capacity 25000 the adjacent pairs are 16/0, 17/1 up to 31/15.
  At 65000 bit 16 moves above bit 15. Query with every one-bit difference and
  with paired differences 16 apart. Only difference 0x80008000 reached
  equals (e64/0). M supplies random signed hashes.
* E2, Observe W and C, Details (details) I and F, Boundary (boundary) Y/Z.
  Insert a power of two before zero. While they are in different groups zero
  comes first. The first power still preceding zero measures effective width.
  Use odd positive fillers to change length and retain the marker. In I and F
  large markers compensate for the bit pairing. F independently checks sorted
  low bits on random hashes for widths 4 through 1048576. I modes -1, 0, 1,
  2, 3, 4, 5 mean untouched, empty batch, singleton batch, empty map copy,
  clear, unsuccessful remove, insert then remove. Y/Z resolve short histories.
  Observe kinds 0..6 mean put, putIfAbsent, computeIfAbsent, merge, singleton
  putAll, one complete batch and the map constructor.
* E3, Extremes (large) and Limit (limit), L. Insert markers for w, w/2 and zero, labelled 1,
  2 and 0. [1,0,2] indicates w and [0,2,1] a larger width. At w = 2^24
  one below 3w/4 still yields w. At 2^25 through 2^27 that integer instead
  yields a larger width, consistent with rounding n to binary32. The last Extremes
  test uses the maximum signed int. Limit repeats the boundaries through 2^27
  under a 2 GiB heap and reads the first element only. The maximum-int
  observation has three complete compiled runs. The interpreted Extremes
  run was interrupted before this case and the new heap ceiling excludes it.
* E4, Observe S. All 508 binary words of lengths 2..8 in one group at width
  16, before and after reaching 12 entries. Bit i gives the side of id i.
  For example S 4 4 (sides 0,0,1,0) changes 0,1,2,3 to 1,0,3,2.
  S 4 3 (1,1,0,0) yields 2,3,1,0.
* E5, Observe W update and W clear, Transfers (transfers) B/Q, Boundary B.
  Observe the width changes even for all-replacement batches. Transfers
  distinguishes the order of pre-existing and incoming colliders. Boundary
  brackets the jump on both sides of floor(w/3) through w = 32768.
* E6, Observe H/C, Details U/V, Transfers A/G/J and Boundary X. H records
  callbacks and sequences, C uses power markers among colliders. Only use C
  while the first entry still indicates width (the 65536 search limit after
  front additions is inconclusive). J varies three successive split bits.
  U/V and A move a hit through an existing group, using equal copies and
  original objects respectively. G compares removal, deleting and retaining
  merges and compute hits. X puts the ninth collider on the load boundary.
* E7, Details T/R and Observe D. T varies both side counts from 0 to 16 in
  a mixed group while doubling, then inserts a new item into each side. R
  varies the insertion permutation, removes descending suffixes and tests
  which end gets the next item. For nine items the change back to appending
  can occur with 2, 3, 4 or 5 remaining. D interleaves removals and additions.
* E8, Overlap (overlap). Two real HashMaps contain [0,1] and [2,3].
  Both workers enter in the same recorded order. A public hashCode callback
  can pause the first on its second item until the second worker returns.
  The two outcomes [0,1,2,3] and [0,2,3,1] differ. Reversing the sequential
  calls gives [2,3,0,1]. This also witnesses the insufficiency of *any*
  permutation of intact calls.
* E9, Contract (retained). Update each member with a fresh equal key by
  each method, then count original references and collect all four views.
* E10, Removal (removal), R and distinct. Repeat the same calls with fresh
  non-comparable keys 128 times at each remaining count. Nine equal-hash
  insertions, deletion of key 8 and addition of key 9 give both [9,0,...,7]
  and [0,...,7,9]. This variability occurs even within one process.
* E11, inputs.py (inputs), Fixed (repeat) and flag_analysis.py (flag-check).
  Compare the actual source sequences, then resubmit them in LinkedHashMaps
  across JVM variants. Nine changed states in one history all have the
  rule 8 flag. No file case changes once its source order is fixed.
* D1, Java SE 17 Javadoc for Object, Integer, Map and ConcurrentHashMap, including
  the constructors, keySet, values, entrySet, forEach, put, putIfAbsent,
  computeIfAbsent, putAll, remove, clear and merge. See REPORT.md for links.
  D2 is the unit 03 interface and common sections 4–6.

## Rules for the library

1. **Entries** (D1, D2, E1, E6, E9). Use caller-supplied stable Java hash and
   equality. Equal keys have equal hashes. Keep the original key on a hit.
   Store one value per equality class, with no Java nulls. Put returns the
   old value. Put-if-absent returns the old reference only on a hit. Compute
   calls the factory only for a missing key and returns the stored value.
   Merge on a miss inserts its input. On a hit it combines the old and
   incoming values, removing on an absent result. Remove returns the previous
   value. Key, value, entry and ordinary forEach traversals share one order.
2. **Grouping** (E1, E2). Treat the hash as unsigned bits and XOR it with its
   high half shifted down 16. Ignore bit 31. Group by the remainder modulo
   the current width. Visit groups in ascending number, each in the sequence
   maintained below. No comparison between different keys is needed beyond
   equality within the supported history.
3. **Starting width** (E2, E3, D1). Use powers of two from 4 to 2^30. Reject
   negative capacities. For an explicit capacity n take the first width w
   with 3w/4 strictly above n rounded to binary32. Cap all growth at 2^30.
   Widths below 4 are observationally collapsed since there is no distinction
   in the order of at most one item and two items already show width 4.
   Leave the no-argument start undecided until the first insertion (16)
   or batch (rule 4 starting at 4). A missing get or remove and a clear on
   an untouched map do not choose a width. The map constructor starts at 16
   and applies rule 4, including on an empty source.
4. **Batch** (E2, E5, E11). Before visiting the first key, grow to at least the
   smallest width strictly above three times the incoming length. This uses
   the whole argument size, including existing keys. Never shrink. Perform
   ordinary puts in the source's actual iteration order. A width increase
   spanning several powers applies rule 6 at each doubling.
5. **Single operations** (D1, E2, E4, E6). A group initially appends missing
   keys at the back. A front-adding group puts missing keys at the front.
   Replacement keeps position. On a put, put-if-absent, compute or merge
   in a back-adding group, apply rule 7 if a miss had at least eight prior
   members, or if a hit occurred at one-based position eight or later.
   Do this after applying the operation, including a deleting merge.
   Then double if an addition reached 3w/4 total live items. Standalone
   remove simply closes the gap. Neither removal nor clear reduces width.
   Clear discards all groups. See rule 8 for the limit on removals.
6. **Doubling** (E4, E5, E6 J, E7 T). Divide each sequence using the next
   bit. For a back-adding group keep its longest constant-side suffix intact.
   Read the earlier prefix backwards, distributing by side, then place the
   suffix after that side's prefix items. Both results still append. For a
   front-adding group keep relative order on each side. A side of seven or
   more continues adding at the front, otherwise it appends.
7. **Long searches** (E6). At widths under 64 grow by a factor of eight
   using three doublings. The group still appends. At width 64 or greater
   switch the affected group to front additions, without moving the
   entries already present. H shows 9 in insertion order then the tenth
   at the front for capacity 43. With capacity 0 the first ten remain in
   insertion order and the eleventh goes to the front.
8. **Determination** (E7, E8, E10, E11, D2). The ordinary API represents sequential
   calls. The caller explicitly marks a history when replaying arrivals of
   potentially overlapping batches. Keep modelling the sequential replay
   but signal false for that history. A clear does not force two different
   concurrent histories to the same width. For sequential histories give
   up order from the first successful deletion from a front-adding group
   until clear. This is a conservative boundary defined by the operation
   itself. Size alone failed to predict which end would be used next in R.
   Continue modelling contents and width, and use insertion order for this
   fallback. With incomplete information, the caller must check the flag.
   No removal is required in the practical workload.

All rules are empirical outside the documented method contracts. The size
boundaries interpolate the measured powers of two. The model has no access to
actual worker schedules or to JVM state.

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2, Linux x86-64. The whole iteration order was compared.

| Test | Maps or states | Different where the module claims an order |
|---|---:|---:|
| One `putAll` per input map, one thread, up to 9,990 input maps | 100,300 maps | 0 |
| Random calls of all methods, with removals | 100,000 maps, 76,797,739 states claimed | 0 |
| One `putAll` for every initial capacity and size from 0 to 5,000 | 25,010,001 maps | 0 |
| 20,000 single puts for every initial capacity from 0 to 5,000 | 5,001 maps | 0 |

The module claims no order (`order_is_determined`) in two cases. After a removal from a group with very many equal
bucket numbers the JVM's own order varied between equal runs. And when several threads fill the map at once, their
order of arrival does not determine it: in 998 of 40,000 such fills the JVM's order was not the one of the same calls
one after the other.

## Provenance: the author's own statement

From the author's report, without its remarks on the working environment. The full report is in the evidence archive.

### Scope and sources

Only the common and unit 03 specifications were opened. Unit 03 refers to
unit 02 for the key interface and driver without including their text.
I could not verify that separate contract under the file restriction.
The isolated `crate/src/key.rs` requires `java_hash_code() -> i32` and
`java_equals(&Self) -> bool` on a borrowed receiver. Exact trait compatibility
and coverage of the externally referenced family list remain unverified.
The library uses only the Rust standard library and forbids unsafe code. All eight regression tests passed in debug and release builds. Formatting
and Clippy with warnings treated as errors passed. The additional merge method takes a combining closure returning an optional
value. A missing result removes the mapping.

Untested regions include the actual product corpus, fills with up to
100 million simultaneous entries, the full distribution of real key hashes,
parallel traversal during mutation, and every possible interleaving. All
predictions assume stable, well-behaved Java keys, non-null mappings,
non-reentrant callbacks and a correctly sized iterator in actual source
order. Very long equal-hash sequences use linear search and can be slow.
No general Java ordering guarantee is claimed beyond these observations.

I used the unit specifications, recorded experiments, and offline knowledge
of the following Java SE 17 public contracts. The addresses identify the
documents. No network or JDK implementation material was used. No page
had to be closed.

* [ConcurrentHashMap](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/concurrent/ConcurrentHashMap.html) and [java.util.concurrent](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/concurrent/package-summary.html)
* [Map](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/Map.html), [HashMap](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/HashMap.html) and [LinkedHashMap](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/LinkedHashMap.html)
* [Object](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/lang/Object.html), [Integer](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/lang/Integer.html) and [String](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/lang/String.html)
* [Java command options](https://docs.oracle.com/en/java/javase/17/docs/specs/man/java.html)
