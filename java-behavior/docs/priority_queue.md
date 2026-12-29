<!-- Rules of `src/priority_queue.rs`, clean-room unit 08: java.util.PriorityQueue and PriorityBlockingQueue. The part between the lines is the
author's model document (MODEL.md in comments). `evidence/`, `probe/` and REPORT.md belong to the evidence archive of the
project, which is not part of this repository. -->

---

# 08 · Position model Q17-08-r1

Q1 is Observe.java from capacity through all offers, Q2 the source
constructors and drains, Q3 the numbered interruption trials and next polls,
Q4 the two iterator series and tied removals. See evidence/run1.txt and
the three identical repeats. Q5 is Fill.java and Q6 is Mix.java, the seeded
differential checks. D means Java SE 17 documentation listed in REPORT.md.
H means the binary heap of Williams (1964) and bottom-up construction
of Floyd (1964), with minimum first. Public operations expose positions
via iteration. These rules describe an equivalent representation only.

1. D, H, Q1, Q2. Use a dense sequence in breadth-first order. With
   zero origin, children of i are 2i+1 and 2i+2. Iteration, array conversion,
   forEach and element order for formatting read this sequence. Peek reads
   position zero. Empty reads/polls return None. A mandatory empty removal
   means NoSuchElementException. Positive initial capacity is a hint only.
   Reject nonpositive capacities with IllegalArgumentException (no message).
   Items represent non-null references. A null offer is a caller-side
   NullPointerException. Clear forgets everything.
2. Q1, Q3, Q4, D. Offer, add and single-threaded put append a candidate,
   comparing candidate on the left to its parent. Move up only on strict
   negative. Repeat until stopped or root. AddAll offers in encounter order.
3. Q2, Q3, Q4, H. For poll, take the last item out of the range and
   consider it for the head vacancy. For downward travel compare left
   child against right (if both exist), choosing right only on positive.
   Compare candidate against the chosen child. Move the child up and
   continue only on positive, otherwise finish. Singletons just disappear.
4. Q2, Q5, H. A sorted set or the same concrete queue kind copies the
   supplied sequence without comparisons. For other collections,
   including the opposite queue kind, apply rule 3's downward travel
   from each parent in decreasing position order. Supply the effective
   comparator (adopt the sorted or same-kind source order, otherwise
   natural). A sorted set can have fewer items than its input.
5. Q3, Q4, Q6, D. Contains and removal use the caller's equality predicate
   in iteration order to first match. Removing last needs no comparison.
   Otherwise try rule 3 at that slot. If the candidate stayed there,
   try rule 2 from that slot. Distinguish reference identity from equality.
6. Q4, Q6. For ordinary iterator removal revisit the vacated position
   unless a replacement travelled up past it. In that case continue at
   the next position and defer that travelling item until the end, in
   order of deferral. The blocking iterator instead visits the original
   sequence, finding each removed identity in the live sequence. Use
   temporary position labels to follow moves. For repeated occurrences
   of the very same Java reference an identity predicate can be supplied.
7. Q3, Q6. Exceptions stop at the recorded comparison. Each completed
   upward/downward step has copied a parent/child into its previous
   vacancy, without yet overwriting the source. An interrupted offer
   does not extend visible length. A poll shrinks before travel. A
   positional removal shrinks too, except that the blocking version
   instead shows a trailing null on interruption. The upward phase
   starts with the replacement already installed. Drain adds the
   head to the destination before attempting each poll. Take on a
   nonempty blocking queue has poll semantics. Empty take would wait.
8. Q3, unit 08 give-ups. Use different Rust types sharing one engine.
   In safe Rust owned T cannot always be duplicated. Swapping along a
   path realizes rules 2–5. On error undo just the unfinished write using
   the old value, or duplicate the previous slot with a caller-supplied
   reference copier. A null factory can encode Q3's trailing null.
   Without the applicable hook, report an unresolved exception state.
   Its borrowed slot view reconstructs the duplicate and/or null.
   Only inspection, resolution or clear is supported until resolved.
   This occurs solely after a throwing comparison, never on a successful
   path with a sound comparator. No threading, waiting or reentrant
   callbacks. Resource limits depend on the host.

Q7 (Identity.java, evidence/refs0.txt) refines rules 5 and 6. For a
repeated object, test whether the original slot now has the *identity*
of the candidate. Even after downward motion, removal of b produced two
x/x comparisons then x/a. Supply set_identity for aliases. On the second
x removed during iteration, the plain queue compared x/f at the cursor,
the blocking queue x/d at the first matching identity. Equal but distinct
xy instances verify the difference from ordinary first-equal removal.
Q8 (Peak.java) uses rule 1 via forEach for the two 100-million-item trials.
Rule 1 permits limiting eager reservation to 2^20 slots as an allocation
choice. Growth does not affect observed priority or comparison behavior
in Q1 and the Q6 capacity sweep.

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2, Linux x86-64. Every element had a serial number, so the choice among equal elements is
visible. A Java driver ran seeded sequences of calls; the module repeated them. The results, the iteration order (at
intervals and at the end) and every comparison with both operands were compared (as digests).

| Workload | Sequences, plain queue | Calls | Sequences, blocking queue | Calls |
|---|---:|---:|---:|---:|
| Fill, copy, construct from a collection, empty | 147,049 | 907,866,803 | 14,749 | 91,058,642 |
| Mixed calls | 1,000,000 | 1,000,000,000 | 100,000 | 100,000,000 |
| Mixed calls, up to 100,000,000 elements | 1,010 | 717,630,289 | 101 | 150,513,028 |
| Merge of up to 10,000 sorted sources with ties | 1,300 | 34,582,219 | 130 | 3,500,840 |
| Initial capacities 1 to 5,000 | 5,000 | 12,547,500 | 500 | 1,257,000 |
| Orderings that break the contract or throw | 10,000 | 10,000,000 | 1,000 | 1,000,000 |

No case differed, with 11,148,835,959 comparisons and 234,132 exceptions thrown by the ordering.

After a comparison that failed, a Java queue can hold one reference twice, or a `null` at its end. A Rust queue which
owns its elements cannot, so `exception_state` reports it and `resolve` settles it with functions of the caller.
Not covered: use from several threads, a blocked `take`, callbacks that change the queue.

## Provenance: the author's own statement

From the author's report, without its remarks on the working environment. The full report is in the evidence archive.

### Limits and give-up

No supported successful operation with a consistent comparator was given up.
Rust cannot manufacture a second owned instance of arbitrary T or a null T.
For a throwing comparator, resolve installs a reference copier and optionally
a null factory. Without the necessary hook, exception_state reports exactly
which slots require representation. Use slots for inspection and try_into_vec
for checked consumption. Resolve or clear before continuing normal operations,
including into_vec. The ordinary owned API alone cannot represent that region.

| Unresolved after a throw without hooks | Plain | Blocking |
|---|---:|---:|
| Duplicate only | 51,928 | 5,030 |
| Trailing null only | 0 | 666 |
| Both | 0 | 167 |

All 57,791 such states matched via the borrowed slot view in a second
replay with hooks disabled. With hooks installed no state was unresolved.
There were zero such cases in nonthrowing workloads. This requires a
comparison failure and cannot arise in the stated nonthrowing practical
case. Actual application failure rates are unknown. Arbitrarily long
continuations after a throw, callbacks on a null sentinel and all alias
patterns were not exhaustively tested. Q3 includes one follow-up poll.

Items for ordinary insertion must represent non-null Java references.
An empty mandatory removal maps None to NoSuchElementException. Empty
take returns None to signal that it would wait. Drain uses Clone for the
reference delivered before polling. Formatting is left to the caller using
the exposed iteration order. No concurrency, real blocking, queue subclass
overrides, reentrant callbacks or failure of the drain destination was tested.
Product files were off limits, so the application comparator audit was not
performed. The commands of the products were not part of this work.

### References

No web pages were retrieved or closed. Offline references used from prior
knowledge and the supplied specifications 00, 04, 07 and 08 were the
Java SE 17 API for
[PriorityQueue](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/PriorityQueue.html),
[PriorityBlockingQueue](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/concurrent/PriorityBlockingQueue.html),
[Queue](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/Queue.html),
[Iterator](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/Iterator.html),
[Comparator](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/Comparator.html),
Williams, [Algorithm 232, Heapsort, CACM 7(6), 1964](https://dl.acm.org/toc/cacm/1964/7/6)
and Floyd, [Algorithm 245, Treesort 3, CACM 7(12), 1964](https://dl.acm.org/toc/cacm/1964/7/12).
The papers supply the general heap algorithms. The operand order, tie rules
and failure states are based on the observations recorded here.
