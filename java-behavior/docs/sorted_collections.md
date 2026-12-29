<!-- Rules of `src/sorted_collections.rs`, clean-room unit 07, second writing: java.util.TreeMap and TreeSet. First part: the rules of the author of this module. Second part: the rules and
experiments of the first author (`given/MODEL.md` in the first part). MODEL.md in the comments of the code is the first part. `evidence/`,
`probe/`, `given/` and REPORT.md belong to the evidence archive of the project, which is not part of this repository. -->

---

# Unit 07: rules for TreeMap and TreeSet

"Given" is `given/MODEL.md` with its experiments T1 to T6 (Observe, Trials, Extra). "Own" is in `probe/` and `evidence/`
here: Gaps (one line per question, `evidence/gaps1.out`) and Walks (random walks, `evidence/walks?.log`).

| Rule | Text | Support |
|---|---|---|
| R1 | A search starts at the root and compares the wanted key, as first operand, with the key of one cell at a time: negative goes left, positive goes right, zero ends it. The answer of every comparison is used once and nothing is checked again. `put` on a hit changes the value only, so the older key object stays. The first key of an empty collection is compared with itself, the answer is ignored, an exception leaves the collection empty. Searching an empty collection compares nothing. A set is a map without values. | Given 1 (T1, T3, T4). Walks: all 13 orderings. |
| R2 | A missed key becomes a red leaf where the search ended. While its parent is red: if the parent's sibling is red, both become black, the grandparent red, and the grandparent is looked at next; otherwise the middle one of the three goes up over the other two (one or two rotations), it becomes black and the former grandparent red. The root becomes black. No comparisons. | Given 2 (T3); Cormen, Leiserson and Rivest, chapter 14. Colours cannot be observed, the paths can. |
| R3 | A cell with two children gets the entry of its successor, whose cell is removed instead. The only child, if any, takes the place of the removed cell. If the removed cell was black, its place has a deficit, which is repaired as in the textbook: a red sibling goes up first; a black sibling with two black children becomes red and the deficit moves to the parent; otherwise a red near child goes up over the sibling if the far child is black, and the sibling goes up over the parent, takes its colour, and the parent and the far child become black. A red cell with a deficit, or the root, becomes black. | Given 3 (T3), same textbook. |
| R4 | A sorted source with the same ordering, going into an empty collection, is taken over without comparisons: each range hangs from its lower median, and the cells on level floor(log2(n+1)), the root being level 0, are red. "Same ordering" means that the two `comparator()` values are both null or `equals`; the same object is not needed. Views (`headSet`, `unmodifiableSortedSet`), skip lists and the key set of a sorted map count as sorted sources; a view with the reverse order does not have the same ordering. Everything else is added one by one in the order of the source, and what was added before a failure stays. `addAll` returns whether the set has grown; for an empty source it returns false, sorted or not. | Given 4 (T1, T2, T5). Own Gaps G1 (return values), G2 (what counts as the same ordering), G4 (failures inside), Walks. |
| R5 | First, last, poll and iteration use positions, never comparisons, in both directions. `Iterator.remove()` removes the entry at the position just visited. | Given 5 (T3, T5). Gaps G5, Walks (both directions). |
| R6 | `floor` and `ceiling` end at a zero. Otherwise, and for `lower` and `higher` always, the walk goes on to a leaf: a cell on the wanted side of the key is remembered and the walk turns towards the key, any other cell, an equal one among them, sends it towards the wanted side. The cell remembered last is the answer. | Given 5 (T3 navigation lines, T5). |
| R7 | `computeIfAbsent` and `merge` search once. `computeIfAbsent` calls the function, with the new key, for a missing key or a null value; null from it changes nothing, and then an empty map makes no comparison at all; on an empty map the function is called before the key is compared with itself. `merge` puts the value for a missing key or a null value without calling the function; otherwise the function gets the old and the new value, and null removes the entry. | Given 6 (T4). Gaps G3, Walks (maps with null values). |

## Decisions that no observation forces

- R8. The cells lie in one vector and are used again after a removal. Cell 0 is every absent link and the place above the
  root, so the repairs need no case for a missing child, a missing parent or the root. This is the sentinel of the textbook.
- R9. The order of iteration is kept as a ring of neighbours in a second vector, closed by cell 0. The first version walked
  through the tree instead. Measured against BTreeMap, the ring made iteration 1.4 (10^5 entries) to 6 (10^3) times faster, for code of the same size.

Rule 7 of the given model is not a rule about Java but describes choices of a program (dense storage by moving the last
cell into a hole). I did not follow it.

---

# 07 · Path model T17-07-r1

The reference is the version in evidence/observe.log. Experiment T1 is
Observe.java through "bulk again", T2 the sorted copies (1..18), T3 the
three insertion, navigation, iterator and deletion series with a search for
every surviving key, T4 the compute and set series. All four outputs agree.
T5 is the seeded Trials.java differential experiment. D refers to Java SE
17 APIs listed in REPORT.md. R refers to the standard red-black algorithms
of Cormen, Leiserson and Rivest, Introduction to Algorithms, chapter 14
(first edition). The colors below are model choices. We can observe paths,
never colors. The tests check the resulting paths by their operand traces.

1. D, T1, T3, T4. Represent Java references by caller payloads. The comparator
   supplies natural or explicit ordering including its own exceptions.
   Compare the request on the left with one visited key at a time. Follow the
   sign (negative left, positive right). Stop at zero, even for an inconsistent
   comparator. At a zero put changes just the value and returns the old one.
   A set uses unit values. The first insertion compares the key with itself,
   ignoring its result but propagating an exception before any change. Empty
   searches do nothing. Never rescan for equality elsewhere. Use the
   comparator anew at each step, with no cached pair results.
2. D, R, T3. Link a missed insertion as a red leaf. With a red parent,
   if the opposite child of the grandparent is red, blacken both children,
   redden the grandparent and reconsider it. Otherwise make the three
   nodes a straight line if needed by rotating the parent, promote the
   middle by rotation and make it black with red former grandparent.
   Blacken the root. A rotation transfers the inner subtree to the
   demoted node. No comparisons during repairs.
3. D, R, T3. Remove a node with two children by substituting its in-order
   successor and deleting that successor at its old position. Otherwise
   unlink directly, splicing up the only child if any. A lost black
   contributes a deficit there. Until at the root or on red, rotate up
   a red sibling if present, exchanging colors with the parent. For a
   black sibling with two black children, redden it and carry the deficit
   to the parent. Otherwise arrange a red far child by rotating a red near
   child over the sibling and exchanging colors if needed. Promote the
   sibling over the parent, inheriting the parent's color and blackening
   the parent and far child. This ends the deficit. Blacken any remaining
   deficit position. Absent links count as black.
4. D, T1, T2, T5. A sorted source with matching ordering into an empty
   tree is taken verbatim in encounter order. Recursively use the lower
   median. For n entries the level floor(log2(n+1)), counting root as
   level zero, if present, is red, with all higher levels black (R
   black-height condition and T5 subsequent update paths). All other
   loads are individual insertions in encounter order including partial
   progress on error. Source describes runtime kind and comparator
   agreement with the effective destination. The sorted overload adopts
   the source comparator. The Map/Collection overload uses natural order.
5. D, T3, T5. Follow outermost links for first/last. Missing endpoints use
   None, also representing NoSuchElementException for mandatory forms.
   Poll removes that physical position. Iterate in structural in-order,
   reversing for the other end. The three views project the same sequence.
   A false retain decision deletes the visited position independent of
   comparator answers. For floor/ceiling return a hit, otherwise remember
   the last eligible ancestor. For lower/higher continue through equality
   toward the smaller/larger side. No backtracking comparisons.
6. D, T4, T5. Compute and merge search only once. Compute calls the function
   on the incoming key only for missing/null values. A null result leaves
   the mapping alone. On an empty tree compute precedes the first self
   comparison. Merge uses the incoming non-null value directly on absence
   or null, otherwise combines old then incoming and deletes on null result.
   Represent a callback's null result with None. Existing nullable payloads
   can use a predicate. Null merge input raises NullPointerException before
   search. Like predicate iteration, callback bodies must not mutate tree
   structure. Delegate object-specific null/comparability checks to caller.
7. Implementation choices for 1–6. Store nodes densely with parent and two
   child indices, updating incident links when compacting the last slot
   into a hole. Retain follows the successor payload through substitution
   and compaction. A sorted load collects the actual iterator before
   assigning edges. This prevents size hints from defining any tree edges.
   All limits here are subject to available memory.

T6 (Extra.java) also checks rules 1–5 on 100,000-entry alternations and
10-million-entry sorted loads. Indices in rule 7 are 32-bit, with the
largest index reserved for no link. This accommodates all stated sizes.

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2, Linux x86-64. After every call the result or the exception, the size, the content in order
and every comparison with both operands in order (as digests). No difference in

- 1,211,218 recorded collections with 1.004 x 10^9 calls and 1.88 x 10^9 comparisons, among them 100 collections of up to
  1,000,000 entries, sorted loads of 10,000,000, and an ordering which fails at every single comparison of 10,000 sequences;
- 1,324,137 collections of another generator with 7.6 x 10^7 calls and 5.6 x 10^8 comparisons: 13 orderings, 11 of them
  broken, null values, bulk loads under broken orderings, iteration from both ends, 963,737 walks with a failure.

Not covered: views of a range, a descending map as an object, `Iterator.remove()` while iterating downwards, callbacks that
change the same map, more than 10,000,000 entries. The caller handles `null` keys and the exceptions for missing elements
(`None` here).

## Origin

The first author derived the rules of the second part from recorded calls. The module was then written anew by a second
author, who had these rules, the recordings, the specification of the unit and the textbook of Cormen, Leiserson and Rivest
from memory (the Javadoc of `TreeMap` names it), and neither the source nor the class files of OpenJDK nor the earlier module.

The second author names what it believes to remember of OpenJDK: a red-black tree after that textbook with one object for each
entry, links to the parent, separate repairs after insertion and deletion, and the building from sorted input by recursion.
It says that it wrote from the rules and the textbook. The storage is its own: cells in a vector with a sentinel, one
rotation that lifts a cell over its parent, one version of each repair for both sides, a ring for the order of iteration. It
saw two names of private types of an earlier program in a list of the interface and used neither. This is the author's own
statement and cannot be verified.
