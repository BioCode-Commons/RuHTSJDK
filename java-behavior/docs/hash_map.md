<!-- Rules of `src/hash_map/`, clean-room unit 02: iteration order of java.util.HashMap and HashSet. The part between the lines is the
author's model document (MODEL.md in comments). `evidence/`, `probe/` and REPORT.md belong to the evidence archive of the
project, which is not part of this repository. -->

---

# Unit 02: iteration order of HashMap and HashSet - the model

JVM: Temurin 17.0.21.1+2. Pnn are the probes in `probe/`, their outputs are in `evidence/Pnn*.txt`. "Rejected" names alternatives which
a probe shows to be wrong; the number is the count of maps (or cases) in which the alternative gave a wrong order.

Words: h is the key's hash code; the *value* of a key is p = h ^ (h >>> 16), a signed 32-bit number. A *bucket* is a class of keys
whose mutual order can depend on the history of the map. *size* is the number of keys. "put calls" are put, putIfAbsent, putAll, add,
addAll. "compute calls" are computeIfAbsent, compute, merge.

## A. Which bucket

- **A1** With n = 2^k buckets a key belongs to bucket p mod n. Buckets are iterated in rising order.
  P01.A-C (all pairs of hash codes 0..39; every single bit of the hash code), P01.D (random pairs for n = 2^2..2^20, 0 wrong).
  Rejected: bucket h mod n (P01.B: bits 16 to 19 of h move the key in a table of 16).
- **A2** The null key is treated as a key with hash code 0. P03.C, P12.C, P12.D.

## B. The first table

- **B1** HashMap() and HashSet(): 16 buckets, limit 12 (see G1), made at the first call which stores a key or is a compute call
  (P02.A; P07.C "computeIfAbsent->null, putAll"). `get`, `remove`, `clear`, `computeIfPresent`, `putAll(empty)` make no table (P07.C).
- **B2** HashMap(c), HashMap(c, f): the smallest power of two that is at least c, at least 1 and at most 2^30. P02.B (every c up to
  5000), P02.E, P20 (c up to 2^31 - 1).
- **B3** putAll of n > 0 entries into a map without a table, and HashMap(Map): the larger of B2 and the smallest power of two that is
  at least (int)(n / f + 1), where quotient and sum are rounded to single precision. P07.A, P07.B, P10 with P10big and P10huge (286 announced sizes up to
  100663305, 0 wrong), P17.C (4000 cases with other f, 0 wrong).
  Rejected: (int)(n / f) + 1 (18 of 286) and double precision (11 of 286), first at n = 12582912; the cases of P17.C, all small, do not tell
  the three apart. 0.75 in place of f (2877 of 4000).
- **B4** clone() makes a map with the same load factor and does putAll of the source in its order. An empty clone has the first table
  of B1 with the limit 12 whatever the load factor and the capacity of the source are. P07.A, P07.C, P17.C.
- **S1** A HashSet behaves as a HashMap with its elements as keys; `add` is a put call. P07, P08, P19.
- **S2** HashSet(Collection) of n elements (repeated ones count): capacity argument max(16, (int)(n / 0.75) + 1), the quotient in single
  precision; then `add` for each. P07.A, P10 (286, 0 wrong). Rejected: the formula of B3 (18 of 286, first at n = 12582912).
  `addAll` makes no room in advance (P07.A).

## O. Order within a bucket

- **O1** A put call appends a new key at the end. P03.A, P01. **O2** A compute call puts a new key in front. P03.A, P08.
- **O3** Calls on a key which is present leave the order alone (P03.B); so does everything that only reads (P04.A). Removal closes the
  gap (P03.B). All views (keySet, values, entrySet, forEach, streams, toString, toArray) give one order (P19).

## G. Growth

- **G1** After a put call has stored a new key: if size > limit, the number of buckets doubles, once. P02.A-C, P04.A.
- **G2** A compute call looks at the limit before anything else, and doubles once if size > limit, also if it then finds the key, stores
  nothing or removes the key; it does not look again afterwards. P02.A, P02.D, P04.A. The other calls never let the table grow (P04.A).
- **G3** putAll of n entries into a map with a table doubles while n > limit, before it stores the first entry; the size of the map plays
  no part. P10 (n up to 100000; a source whose keys are all equal), P07.C-E. Rejected: doubling once (P10); size + n (P07.D).
- **G4** Growth divides bucket b of n into b and b + n; each half keeps the order (chains). P03.D (60000 maps, 0 wrong).
- **G5** The limit of a table with n buckets and load factor f is (int)(n * f) (exact in single precision, n being a power of two; P17.B);
  if the product is 2^30 or more it is 2^31 - 1. Growth from 16 buckets or more doubles the limit instead, as a 32-bit number which may overflow to a negative one (then
  every new key lets the table grow); if the doubled limit is 0 it is computed. P17.A (1500 maps, 0 wrong), P17.D (105 maps with
  enormous load factors, 0 wrong).
  Rejected (P17.A / P17.D): doubling from 1, 2, 4, 8, 32, 64 buckets on (56/29, 55/29, 49/29, 36/29, 58/36, 127/52), never doubling
  (809/52), a doubled 0 stays 0 (5/1), no 2^31 - 1 (0/15), no overflow (0/52).
- **R3** The table never becomes smaller: remove, Iterator.remove, removeIf, clear. P04.C.

## C. Crowded buckets

- **C1** A put call that brings a new key into a chain of 8 or more keys makes the bucket crowded. Rejected: 7, 9 (P16 H1: 1868, 1691
  of 4000). **C2** For a compute call: 7 or more keys. Rejected: 6, 8 (P16 H2: 2024, 2080). Also P06.A.
- **C3** Crowded, in a table of fewer than 64 buckets: the table doubles once, nothing else happens. From 64 buckets on: the chain
  becomes a tree (T1). Rejected: 32, 128 (P16 H3: 2303, 2757). Also P06.A.
- **C4** C1 and C3 come before G1. Rejected: the other way round (P16 H8: 56 and 27 of 4000).

## T. Trees

A bucket which is a tree has a list, which is the order of iteration, and a red-black tree over the same keys, which is that of the
textbook (Cormen, Leiserson, Rivest, Stein, "Introduction to Algorithms", chapter 13). The search paths, and with them the shape of the
tree, are visible in the calls of `equals` and `compareTo` (P06.B, P15).

- **T1** Formation: the keys are inserted into an empty tree in the order of the chain; the list keeps that order. Then T2. P06.B, P12.
- **T2** The root goes to the front of the list; the others keep their order. This follows every formation, every insertion and every
  removal by key. P12, P15remove (401661 trees, the root always first).
- **T3** Insertion, put calls and compute calls alike: the new key goes into the list directly behind the key that becomes its parent, before the
  tree is repaired; then T2. P06.B, P12. Rejected: compute calls put it in front (P16 H6: 2243 of 4000).
- **T4** Growth divides the list as in G4. A half of at most 6 keys becomes a chain, a larger one is formed anew (T1).
  Rejected: 5, 7, 8 (P16 H4: 170, 120, 237 of 4000).
- **T5** If all keys go to one half and there are more than 6 of them, the tree stays as it is. Rejected: formed anew (P16 H5: 676 of
  4000). A tree of a single key stays a tree as well; trees of 2 to 6 keys become chains (P18, 4000 maps for each size).
- **T6** `remove` and all calls like it (R1): if the root has no left child, or the root's left child has no left child, before the removal,
  the bucket becomes a chain in the order of the list. Otherwise T7, T2. P15remove: 441661 removals; of the 361 occurring patterns of
  the 15 uppermost places of the tree none occurs with both outcomes, and this place is the only single one that decides.
- **T7** Deletion as in the textbook; a node with two children is replaced by its successor. Rejected: predecessor (P16 H7: 1158 of 4000).
- **T8** `Iterator.remove` and all calls like it (R2): T7 only. The bucket never becomes a chain, and the root is not moved (P15iterator).
- **R1** like `remove(key)`: remove(key, value), compute, merge and computeIfPresent whose function returns null, keySet().remove,
  entrySet().remove, removeAll with an argument smaller than the set. **R2** like `Iterator.remove`: the iterators of the three views,
  removeIf on the views, values().remove, retainAll, removeAll with an argument that is not smaller. P16.C (each of the 16 calls alone,
  0 wrong; the other assumption is wrong in 843 or 844 of 4000).
- **T9** Order of the keys in the tree: by the value p as a signed number; then by `compareTo`, if both keys are of one class which itself
  declares `Comparable<that class>` (P11.A); then by `getClass().getName()`, with null before everything; then D1. P12.A-F, 0 wrong.
  Rejected (of 5000): h signed (13), h or p unsigned (4975), no class name (4597 or more in each of C, D, F), the simple name (4953 or more
  in D), null after everything (4605 or more).

## D. What is not a function of the calls

- **D1** Two keys of one class with equal hash codes and no order by `compareTo` (not called, or 0) are ordered in a tree by
  `System.identityHashCode` (P12.E, 5000 maps, 0 wrong with it, 4990 wrong without). It differs between objects with equal content: 60 maps
  built alike in one JVM have different first keys (P11.E). The crate then says "not determined".
  Three fresh JVMs do NOT show this: a single-threaded program gets the same identity hash codes in every run. The driver therefore
  builds every map twice within one JVM.

The collectors on a sequential stream (P08): groupingBy(f) and groupingBy(f, d) give a HashMap filled as by computeIfAbsent;
toMap(k, v) a HashMap as by putIfAbsent; toMap(k, v, m) a HashMap as by merge; toSet() a HashSet as by add. partitioningBy gives a class of
its own, always false before true.

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2, Linux x86-64. 3,658,943 maps and sets with 6.2 x 10^9 calls: every size from 0 to 5000 by
`put`, random and systematic collisions, initial capacities, load factors, maps of 10^5 to 10^7 entries and one of 10^8,
removal in each way, and the collectors on a sequential stream. 455 million orders were compared; no difference remains.
Different heaps, processor counts, garbage collectors, locales and time zones gave the same orders.

Not determined by the JVM itself, and reported by `order_is_determined()`: several keys of one class with equal hash codes
and no `compareTo` in a crowded bucket. Not covered: growth beyond an initial capacity above 2^21, functions which throw or
change the map, changes during an iteration, and keys whose `equals`, `hashCode` and `compareTo` contradict each other.

## Provenance: the author's own statement

From the author's report, without its remarks on the working environment. The full report is in the evidence archive.

### 1. Did a rule or constant come to the author before its experiment?

**Yes, most of them.** I am a language model; the source of the JDK, or text about it, was in all likelihood part of my training. I did not
open any such source for this work, but I cannot claim ignorance, and the reader has to judge what this means for the clean room.

- **Expected before the experiment:** 16 first buckets, load factor 0.75, h ^ (h >>> 16), growth by doubling (B1, A1, G1); the later
  growth and the front position of the compute calls (G2, O2); the constants 8, 7, 64 and 6 (C1-C3, T4); that crowded buckets are red-black
  trees, the new key goes behind its parent, the root to the front (T1-T3); that a whole tree may be kept (T5, first half); the condition for
  falling back to a chain (T6) and that Iterator.remove differs (T8); the criteria compareTo, class name, identity hash code (T9, D1); the
  rounding of the presizing (B3); of the load factors: doubling from 16 buckets on, computing anew at 0, the bound 2^30 (G5).
- **What the expectation did:** it decided which hypotheses I tried first, and so the probes were aimed. Most models fitted at the first
  attempt; that is a consequence of this, not of skill in guessing.
- **What the experiments did on their own:** the condition T6 was read out of 441661 recorded removals by a program that tried every
  combination of up to four places of the tree. The rejected alternatives were run in the same way as the rule that was kept.
- **Came from the data alone, against my expectation:** a tree of a single key survives growth (T5, second half; found because 3 of
  36000 maps were wrong, `evidence/cmp-stage1-with-3-wrong.txt`, then P18); the limit of 12 of an empty clone whatever its load factor
  (B4); that putAll doubles repeatedly was open (G3); that three fresh JVMs do not reveal identity hash codes (D1).
- **The Rust code** was written from MODEL.md and the textbook, with a layout of its own (entries in one vector in the order of insertion,
  numbers instead of references, holes). No names or passages were taken from the JDK knowingly.

Exposure during the work: one exception trace of a failing driver (null key in groupingBy) showed names of JDK-internal frames on my
screen. Nothing was derived from it and it is not in `evidence/`.

### 7. Documents

Java SE 17 API documentation (from memory of its text, no pages were opened): HashMap, HashSet, AbstractSet.removeAll, Map, Collectors,
Object.hashCode, System.identityHashCode, String and the boxed classes. IEEE 754-2019 for the rounding. Cormen, Leiserson, Rivest, Stein,
"Introduction to Algorithms", chapter 13 (red-black trees), from memory. No web page was opened, so none had to be closed.
